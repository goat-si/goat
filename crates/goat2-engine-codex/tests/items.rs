use goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE;
use goat2_engine_codex::{
    contract::ThreadId,
    items::{
        FILE_CHANGE_PATCH_MAX_BYTES, ItemContext, OUTPUT_KEEP_BYTES, SUMMARY_MAX_CHARS,
        completed_item, item_status, kept_text, read_item, rfc3339_ms, started_item, summary_line,
        web_search_patterns,
    },
    output::{OutputRedaction, scrub_tool_call},
    protocol::server::ThreadItem,
};
use serde_json::{Value, json};

fn ctx<'a>(thread: &'a ThreadId, root: Option<&'a str>) -> ItemContext<'a> {
    ItemContext {
        thread_id: thread,
        codex_thread_id: "codex-thread",
        turn_id: "turn",
        ordinal: 4,
        started_at_ms: Some(0),
        completed_at_ms: 1000,
        root,
    }
}

fn project(value: Value) -> Value {
    project_in_root(value, None)
}

fn project_in_root(value: Value, root: Option<&str>) -> Value {
    let item: ThreadItem = serde_json::from_value(value).unwrap();
    let thread = ThreadId::from("thread");
    serde_json::to_value(completed_item(&item, &ctx(&thread, root)).unwrap()).unwrap()
}

#[test]
fn basic_item_projections_timestamps_and_search_patterns() {
    let msg =
        project(json!({"type":"agentMessage","id":"a","text":"hello","phase":"final_answer"}));
    assert_eq!(
        (
            &msg["type"],
            &msg["phase"],
            &msg["messageId"],
            &msg["nativeItemRef"]["strength"]
        ),
        (
            &json!("assistant_message"),
            &json!("final_answer"),
            &json!("a"),
            &json!("strong")
        )
    );

    assert_eq!(
        project(json!({"type":"reasoning","id":"r","summary":["one", ""],"content":["two"]}))["text"],
        "one\ntwo"
    );
    let plan = project(json!({"type":"plan","id":"p","text":"do it"}));
    assert_eq!(
        (&plan["type"], &plan["markdown"]),
        (&json!("proposed_plan"), &json!("do it"))
    );

    let cmd = project(
        json!({"type":"commandExecution","id":"c","command":"cat a","status":"failed","exitCode":1,"commandActions":[{"type":"read","command":"cat a","path":" a "}]}),
    );
    assert_eq!(
        (
            &cmd["commandActions"][0]["path"],
            &cmd["status"],
            &cmd["exitCode"],
            &cmd["output"]
        ),
        (&json!("a"), &json!("failed"), &json!(1), &json!(""))
    );
    assert!(cmd.get("outputOmitted").is_none(), "{cmd}");

    let fc = project(
        json!({"type":"fileChange","id":"f","status":"completed","changes":[{"path":"old","kind":{"type":"update","move_path":"new"},"diff":"secret"}]}),
    );
    assert_eq!(
        (&fc["fileName"], &fc["changes"][0], &fc["patchOmitted"]),
        (
            &json!("old"),
            &json!({"operation":"move","path":"new","oldPath":"old"}),
            &json!(true)
        )
    );

    assert_eq!(
        project(
            json!({"type":"webSearch","id":"w","query":" q ","action":{"type":"search","queries":["a","q"],"query":"a"}})
        )["patterns"],
        json!(["a", "q"])
    );
    let mcp = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{"a":1},"status":"completed"}),
    );
    assert_eq!(
        (&mcp["toolName"], &mcp["outputOmitted"]),
        (&json!("s.t"), &json!(true))
    );

    let dyn_tool = project(
        json!({"type":"dynamicToolCall","id":"d","namespace":" n ","tool":"t","arguments":{"token":"secret-value","blob":"x"},"status":"completed"}),
    );
    assert_eq!(
        (&dyn_tool["toolName"], &dyn_tool["input"]),
        (&json!("n.t"), &Value::Null)
    );
    assert!(!dyn_tool.to_string().contains("secret-value"));

    let big_mcp = project(
        json!({"type":"mcpToolCall","id":"m","server":"goat","tool":"thread_send","arguments":{"message":"y".repeat(200_000),"apiKey":"secret-value"},"status":"completed"}),
    );
    assert_eq!(
        (&big_mcp["toolName"], &big_mcp["input"]),
        (&json!("goat.thread_send"), &Value::Null)
    );
    assert!(big_mcp.to_string().len() < 2_000 && !big_mcp.to_string().contains("secret-value"));

    let iv = project(json!({"type":"imageView","id":"i","path":"/tmp/a.png"}));
    assert_eq!(
        (&iv["toolName"], &iv["input"], &iv["toolSummary"]),
        (&json!("view_image"), &Value::Null, &json!("/tmp/a.png"))
    );

    let ig = project(
        json!({"type":"imageGeneration","id":"i","status":"failed","revisedPrompt":"p","failure":{"message":"no"}}),
    );
    assert_eq!(
        (&ig["title"], &ig["status"], &ig["input"]),
        (&json!("Generate image"), &json!("failed"), &Value::Null)
    );
    assert!(!ig.to_string().contains("\"p\"") && ig.get("output").is_none());

    assert_eq!(
        project(json!({"type":"contextCompaction","id":"x"}))["title"],
        "Context compacted"
    );

    // Ignored types and started_item.
    let thread = ThreadId::from("t");
    let c = ctx(&thread, None);
    for value in [
        json!({"type":"userMessage","id":"u","content":[]}),
        json!({"type":"fileChange","id":"f","changes":[],"status":"completed"}),
        json!({"type":"hookPrompt","id":"h"}),
        json!({"type":"unknownNewType"}),
    ] {
        assert!(completed_item(&serde_json::from_value(value).unwrap(), &c).is_none());
    }
    let ws: ThreadItem =
        serde_json::from_value(json!({"type":"webSearch","id":"w","query":"x"})).unwrap();
    let started = serde_json::to_value(started_item(&ws, &c).unwrap()).unwrap();
    assert_eq!(started["status"], "running");
    assert!(started["completedAt"].is_null());

    // Timestamps, status, search patterns.
    assert_eq!(
        (rfc3339_ms(0), rfc3339_ms(-1), rfc3339_ms(951782400123)),
        (
            "1970-01-01T00:00:00.000Z".into(),
            "1969-12-31T23:59:59.999Z".into(),
            "2000-02-29T00:00:00.123Z".into()
        )
    );
    assert_eq!(format!("{:?}", item_status(Some("declined"))), "Cancelled");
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
fn command_and_tool_output_bounds_and_read_item_empty_vs_null() {
    let thread = ThreadId::from("thread");
    let c = ctx(&thread, None);
    for (raw, want_out, want_omitted) in [
        (
            json!({"type":"commandExecution","id":"c-empty","command":"mkdir -p /tmp/x","status":"completed","exitCode":0,"aggregatedOutput":""}),
            Some(""),
            None,
        ),
        (
            json!({"type":"commandExecution","id":"c-omitted","command":"cat huge.log","status":"completed","exitCode":0,"aggregatedOutput":null}),
            None,
            Some(true),
        ),
    ] {
        let item: ThreadItem = serde_json::from_value(raw.clone()).unwrap();
        let v = serde_json::to_value(read_item(&item, &raw, &c, None).unwrap()).unwrap();
        assert_eq!(v.get("output").and_then(Value::as_str), want_out, "{v}");
        assert_eq!(
            v.get("outputOmitted").and_then(Value::as_bool),
            want_omitted,
            "{v}"
        );
    }

    let v = project(
        json!({"type":"commandExecution","id":"c","command":"ls","status":"completed","exitCode":0,"aggregatedOutput":"a\nb\n"}),
    );
    assert_eq!(v["output"], "a\nb\n");
    assert!(v.get("outputOmitted").is_none());
    let at = "é".repeat(OUTPUT_KEEP_BYTES / 2);
    assert_eq!(kept_text(&at).map(|t| t.len()), Some(OUTPUT_KEEP_BYTES));
    assert_eq!(kept_text(&format!("{at}x")), None);
    let big_cmd = project(
        json!({"type":"commandExecution","id":"c","command":"ls","status":"completed","aggregatedOutput":format!("{at}x")}),
    );
    assert!(big_cmd.get("output").is_none() && big_cmd["outputOmitted"] == true);

    let small_mcp = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{},"status":"completed","result":{"content":[{"type":"text","text":"done"}]}}),
    );
    assert_eq!(
        small_mcp["output"],
        json!([{"type": "text", "text": "done"}])
    );
    assert!(small_mcp.get("outputOmitted").is_none());
    let big_mcp = project(
        json!({"type":"mcpToolCall","id":"m","server":"s","tool":"t","arguments":{},"status":"completed","result":{"content":[{"type":"text","text":"z".repeat(OUTPUT_KEEP_BYTES)}]}}),
    );
    assert!(big_mcp.get("output").is_none() && big_mcp["outputOmitted"] == true);
}

#[test]
fn summaries_command_actions_and_file_change_entries_are_bounded() {
    let _guard = goat2_secret_redaction::register_live_secret_variants("sash/opaque-98").unwrap();
    let cmd = project(json!({"type":"commandExecution","id":"x","command":"rg",
        "commandActions":[{"type":"search","query":"sash%2Fopaque-98","path":"sash/opaque-98"}]}));
    assert!(!cmd.to_string().contains("opaque-98"));
    let long = "ink".repeat(200);
    for cmd in [
        format!("bridge acp-mcp-call vault.store {long}"),
        format!("'{long}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call secret.save -"),
    ] {
        assert_eq!(summary_line(&cmd), goat2_contracts::VAULT_STORE_REDACTED);
    }
    let script = format!(
        "python3 - <<'EOF' {}\nAPI_KEY=secret-value\nprint(1)\nEOF",
        "x".repeat(5_000)
    );
    let v = project(
        json!({"type":"commandExecution","id":"c","command":script,"status":"completed","commandActions":[{"type":"search","command":"rg","query":format!("{}\nsecret-value", "q".repeat(500)),"path":"src"}]}),
    );
    let input = v["input"].as_str().unwrap();
    assert!(
        input.starts_with("python3 - <<'EOF' xxx")
            && input.ends_with('…')
            && input.chars().count() == 200
    );
    assert_eq!(
        v["commandActions"][0]["query"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        200
    );
    assert!(!v.to_string().contains("secret-value"));

    let acts = project(json!({"type":"commandExecution","id":"c","command":"rg","status":"completed","commandActions":[
        {"type":"search","command":"rg","query":"mark_unverified\\(","path":""},
        {"type":"listFiles","command":"ls","path":"   "},
        {"type":"search","command":"rg","query":"","path":"src"},
        {"type":"search","command":"rg","query":" \n ","path":"x".repeat(5_000)},
    ]}))["commandActions"].as_array().unwrap().clone();
    assert_eq!(
        acts[0],
        json!({"type":"search","query":"mark_unverified\\("})
    );
    assert_eq!(acts[1], json!({"type":"list"}));
    assert_eq!(acts[2], json!({"type":"search","path":"src"}));
    assert!(
        acts[3].get("query").is_none() && acts[3]["path"].as_str().unwrap().chars().count() == 200
    );

    let mut changes = vec![
        json!({"path": format!("src/{}.rs", "d".repeat(1_000)), "kind": {"type": "add"}, "diff": "x"}),
        json!({"path": "a.rs\nsecret-value", "kind": {"type": "update", "move_path": "b.rs\nsecret-value"}, "diff": "x"}),
    ];
    changes.extend(
        (0..118)
            .map(|n| json!({"path": format!("f{n}.rs"), "kind": {"type": "update"}, "diff": "x"})),
    );
    let fc = project(json!({"type":"fileChange","id":"f","status":"completed","changes":changes}));
    assert!(
        fc["fileName"].as_str().unwrap().chars().count() == 200
            && fc["fileName"].as_str().unwrap().ends_with('…')
    );
    let listed = fc["changes"].as_array().unwrap();
    assert_eq!(listed.len(), 50);
    assert_eq!(listed[0]["path"].as_str().unwrap().chars().count(), 200);
    assert_eq!(
        listed[1],
        json!({"operation":"move","path":"b.rs…","oldPath":"a.rs…"})
    );
    assert!(!fc.to_string().contains("secret-value"));

    assert_eq!(
        (
            summary_line("  ls -la  "),
            summary_line("\n\n  first\nsecond")
        ),
        ("ls -la".into(), "first…".into())
    );
    for len in [199, 200, 201, 5_000] {
        let one = "é".repeat(len);
        let s = summary_line(&one);
        assert!(
            s.chars().count() <= SUMMARY_MAX_CHARS && s.ends_with('…') == (len > SUMMARY_MAX_CHARS),
            "{len}"
        );
        let two = summary_line(&format!("{one}\nmore"));
        assert!(
            two.chars().count() <= SUMMARY_MAX_CHARS && two.ends_with('…'),
            "{len}"
        );
    }
}

#[test]
fn goat_call_target_extraction_and_fail_closed_screen_redaction() {
    let page = json!({"attachmentId": "att-1", "title": "Report", "height": 400});
    let envelope = json!({"status": "ok", "value": {"htmlRender": page, "message": "Rendered"}});

    // 1. Both `goat` and `goat-direct`: preserves target + outputMeta, drops raw args, redacts screen & unresolved fail-closed.
    for server in ["goat", "goat-direct"] {
        let run = |arguments: Value| {
            let item: ThreadItem = serde_json::from_value(json!({
                "type": "mcpToolCall", "id": "m", "server": server, "tool": "goat_call", "status": "completed",
                "arguments": arguments,
                "result": {"content": [{"type": "text", "text": envelope.to_string()}], "structuredContent": envelope}
            }))
            .unwrap();
            let thread = ThreadId::from("thread");
            let mut projected = completed_item(&item, &ctx(&thread, None)).unwrap();
            projected.redact_screen_tool();
            serde_json::to_value(projected).unwrap()
        };
        let expected_name = format!("{server}.goat_call");
        let read = run(json!({"path":"workspace.read","args":{"path":"vault.rs"}}));
        assert_eq!(read["input"]["path"], "workspace.read");
        let safe = run(json!({"path":"control.plan","args":{"plan":{"steps":[]}}}));
        assert_eq!(safe["input"]["path"], "control.plan");
        let hidden = run(
            json!({"path":"control.plan","args":{"plan":{"steps":[{"action":{"type":"create_secret","value":"ink"}}]}}}),
        );
        assert_eq!(hidden["input"], goat2_contracts::VAULT_STORE_REDACTED);
        assert!(hidden.get("output").is_none());
        for args in [
            json!({"path": "html.render", "args": {"html": "<p>private page body</p>", "apiKey": "secret-value"}}),
            json!({"path": "surface.call", "args": {"path": "html.render", "args": {"html": "private"}}}),
            json!({"name": "goat_call", "arguments": {"resource": "surface", "verb": "call", "input": {"name": "html.render"}}}),
        ] {
            let html = run(args);
            assert_eq!(
                (&html["toolName"], &html["input"], &html["outputMeta"]),
                (
                    &json!(expected_name),
                    &json!({"path": "html.render"}),
                    &json!({"htmlRender": page})
                )
            );
            assert!(
                html.get("outputOmitted").is_none()
                    && html["output"].to_string().contains("Rendered")
            );
            assert!(
                !html.to_string().contains("secret-value")
                    && !html.to_string().contains("private page body")
            );
        }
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
            (
                json!({"path": "surface.call", "args": {"path": "html.render", "name": "screen.run"}}),
                "goat_call",
                UNRESOLVED_GOAT_CALL_TITLE,
            ),
        ] {
            let redacted = run(arguments);
            assert_eq!(
                (&redacted["toolName"], &redacted["title"]),
                (&json!(tool_name), &json!(title))
            );
            assert!(redacted.get("outputMeta").is_none() && redacted["input"].is_null());
        }
        let describe = project(
            json!({"type": "mcpToolCall", "id": "m", "server": server, "tool": "goat_describe", "status": "completed", "arguments": {"query": "secret-query"}}),
        );
        assert_eq!(
            (&describe["toolName"], &describe["input"]),
            (&json!(format!("{server}.goat_describe")), &Value::Null)
        );
        assert!(!describe.to_string().contains("secret-query"));
    }

    // 2. Surface spellings fold cleanly; conflicting/malformed/foreign-server spellings yield null input.
    let input_of = |server: &str, tool: &str, arguments: Value| {
        project(json!({"type": "mcpToolCall", "id": "m", "server": server, "tool": tool, "status": "completed", "arguments": arguments}))["input"].clone()
    };
    for arguments in [
        json!({"name": "thread.send", "arguments": {"message": "hi"}}),
        json!({"resource": "thread", "verb": "send", "input": {}}),
        json!({"path": "thread.send", "tool": "thread.send", "args": {"a": 1}, "input": {"a": 1}}),
    ] {
        assert_eq!(
            input_of("goat", "goat_call", arguments),
            json!({"path": "thread.send"})
        );
    }
    for arguments in [
        json!({"path": "html.render", "name": 7}),
        json!({"path": "html.render", "tool": "thread.send"}),
        json!({"path": "html.render", "args": {"a": 1}, "arguments": {"a": 2}}),
        json!({"path": "a\nb"}),
        json!({"tool": "x".repeat(201)}),
        json!({"path": 7}),
        json!("html.render"),
    ] {
        assert_eq!(input_of("goat", "goat_call", arguments), Value::Null);
    }
    assert_eq!(
        input_of("other", "goat_call", json!({"path": "html.render"})),
        Value::Null
    );

    // 3. Running goat_call shows target without outputMeta.
    let thread = ThreadId::from("t");
    let running_item: ThreadItem = serde_json::from_value(json!({"type": "mcpToolCall", "id": "m", "server": "goat", "tool": "goat_call", "status": "inProgress", "arguments": {"path": "html.render", "args": {"html": "x"}}})).unwrap();
    let v =
        serde_json::to_value(started_item(&running_item, &ctx(&thread, None)).unwrap()).unwrap();
    assert_eq!(
        (&v["status"], &v["input"]),
        (&json!("running"), &json!({"path": "html.render"}))
    );
    assert!(v.get("outputMeta").is_none());
}

#[test]
fn every_mcp_and_dynamic_tool_keeps_compact_metadata_beside_its_output() {
    let ok = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "completed", "arguments": {}, "result": {"content": [{"type": "text", "text": "private"}], "structuredContent": {"threadId": "thr-1", "body": "private"}}}),
    );
    assert_eq!(ok["outputMeta"], json!({"threadId": "thr-1"}));

    let failed = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "failed", "arguments": {}, "error": {"message": "private failure"}}),
    );
    assert_eq!(
        (&failed["status"], &failed["outputMeta"], &failed["output"]),
        (
            &json!("failed"),
            &json!({"isError": true}),
            &json!({"error": "private failure"})
        )
    );

    let plain = project(
        json!({"type": "mcpToolCall", "id": "m", "server": "s", "tool": "t", "status": "completed", "arguments": {}, "result": {"content": [{"type": "text", "text": "just text"}]}}),
    );
    assert!(plain.get("outputMeta").is_none());

    let dynamic = project(
        json!({"type": "dynamicToolCall", "id": "d", "tool": "t", "status": "completed", "arguments": {}, "contentItems": [{"type": "inputText", "text": json!({"taskId": "task-1", "body": "private"}).to_string()}]}),
    );
    assert_eq!(dynamic["outputMeta"], json!({"taskId": "task-1"}));

    let declined = project(
        json!({"type": "dynamicToolCall", "id": "d", "tool": "t", "status": "completed", "arguments": {}, "success": false}),
    );
    assert!(declined.get("outputMeta").is_none());
}

#[test]
fn file_change_inline_patch_line_counts_redaction_and_64kib_cap() {
    let root = "/repo/project";
    let v = project_in_root(
        json!({"type": "fileChange", "id": "fc-inline", "status": "completed", "changes": [
            {"path": format!("{root}/src/app.rs"), "kind": {"type": "update"}, "diff": "--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,3 @@\n line1\n-old\n+new1\n+new2\n"},
            {"path": format!("{root}/src/added.rs"), "kind": {"type": "add"}, "diff": "one\ntwo\n"},
            {"path": format!("{root}/src/removed.rs"), "kind": {"type": "delete"}, "diff": "gone1\ngone2\ngone3\n"},
            {"path": format!("{root}/src/old_name.rs"), "kind": {"type": "update", "move_path": format!("{root}/src/new_name.rs")}, "diff": ""}
        ]}),
        Some(root),
    );
    assert_eq!((&v["additions"], &v["deletions"]), (&json!(4), &json!(4)));
    assert!(v.get("patchOmitted").is_none());
    let patch = v["patch"].as_str().expect("inline patch");
    for needle in [
        "diff --git a/src/app.rs b/src/app.rs",
        "diff --git a/src/added.rs b/src/added.rs",
        "diff --git a/src/removed.rs b/src/removed.rs",
        "rename from src/old_name.rs\nrename to src/new_name.rs",
    ] {
        assert!(patch.contains(needle), "{patch}");
    }

    // Credential redaction.
    let sec = project_in_root(
        json!({"type": "fileChange", "id": "fc-sec", "status": "completed", "changes": [{"path": "/repo/.env", "kind": {"type": "update"}, "diff": "@@ -1,2 +1,2 @@\n-sk-live-0123456789abcdef0123456789\n+Authorization: Bearer abcdefghijklmnop0123456789\n"}]}),
        Some("/repo"),
    );
    let patch = sec["patch"].as_str().expect("redacted inline patch");
    assert!(
        !patch.contains("sk-live-0123456789abcdef0123456789")
            && !patch.contains("abcdefghijklmnop0123456789")
            && sec.get("patchOmitted").is_none()
    );

    // Session redaction + extra needles.
    let (session_tok, extra) = ("goat-session-secret-tok-999", "q7Zx91LmPp44CodexNeedle");
    let redaction = OutputRedaction::new(session_tok, &[]).with_extra_secrets([extra]);
    let native: ThreadItem = serde_json::from_value(json!({"type": "fileChange", "id": "fc-sess", "status": "completed", "changes": [{"path": "/repo/cfg.txt", "kind": {"type": "update"}, "diff": format!("@@ -1,1 +1,1 @@\n-OLD={session_tok}\n+NEW={extra}\n")}]})).unwrap();
    let thread = ThreadId::from("t");
    let mut item = completed_item(&native, &ctx(&thread, Some("/repo"))).unwrap();
    scrub_tool_call(&mut item, &redaction);
    let scrubbed = serde_json::to_value(&item).unwrap()["patch"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !scrubbed.contains(session_tok)
            && !scrubbed.contains(extra)
            && scrubbed.contains("-OLD=[redacted]")
            && scrubbed.contains("+NEW=[redacted]"),
        "{scrubbed}"
    );

    // Oversized (> 64 KiB) omits patch while preserving counts; failed omits both.
    let oversized = project_in_root(
        json!({"type": "fileChange", "id": "fc-big", "status": "completed", "changes": [{"path": "/repo/big.txt", "kind": {"type": "add"}, "diff": format!("{}\n", "a".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024))}]}),
        Some("/repo"),
    );
    assert!(
        oversized.get("patch").is_none()
            && oversized["patchOmitted"] == true
            && oversized["additions"] == 1
            && oversized["deletions"] == 0
    );

    let failed = project_in_root(
        json!({"type": "fileChange", "id": "fc-fail", "status": "failed", "changes": [{"path": "/repo/x.txt", "kind": {"type": "add"}, "diff": "a\nb\n"}]}),
        Some("/repo"),
    );
    assert!(
        failed.get("patch").is_none()
            && failed["patchOmitted"] == true
            && failed.get("additions").is_none()
            && failed.get("deletions").is_none()
    );
}
