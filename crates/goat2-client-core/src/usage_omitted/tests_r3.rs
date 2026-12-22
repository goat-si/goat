//! Unit tests for Wave 21-R Lane R3 (matched flag, type changes, turn detail fields, direct usage).

use serde_json::{Value, json};

use super::*;

const TYPE_CHANGE_PATCH: &str = concat!(
    "diff --git a/z.txt b/z.txt\n--- a/z.txt\n+++ b/z.txt\n@@ -1 +1 @@\n-z1\n+z2\n",
    "diff --git a/link b/link\ndeleted file mode 100644\n--- a/link\n+++ /dev/null\n@@ -1 +0,0 @@\n-regular\n",
    "diff --git a/link b/link\nnew file mode 120000\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+target\n",
);

#[test]
fn inline_diff_shows_both_halves_of_a_type_change() {
    let item = json!({ "type": "file_change", "patch": TYPE_CHANGE_PATCH }).to_string();
    let diff =
        parse_file_change_inline_diff_json(&item, &["link".to_owned()], None, None, None, false)
            .unwrap();
    let patch = diff.patch.expect("matched sections");
    assert!(patch.contains("-regular"), "{patch}");
    assert!(patch.contains("+target"), "{patch}");
    assert!(!patch.contains("z.txt"), "{patch}");
    assert!(patch.find("-regular") < patch.find("+target"), "{patch}");
}

#[test]
fn extract_file_patch_reports_whether_a_requested_path_matched() {
    let paths = |list: &[&str]| -> Vec<String> { list.iter().map(|p| (*p).to_owned()).collect() };

    let hit = extract_file_patch(TYPE_CHANGE_PATCH, &paths(&["/repo/link"]), Some("/repo"));
    assert!(hit.matched);
    assert!(hit.patch.contains("-regular") && hit.patch.contains("+target"));
    assert!(!hit.patch.contains("z.txt"));

    // Another file's diff must be recognisable as such.
    let miss = extract_file_patch(TYPE_CHANGE_PATCH, &paths(&["src/other.rs"]), None);
    assert!(!miss.matched);
    assert_eq!(miss.patch, TYPE_CHANGE_PATCH.trim_end());

    // One match is enough, and only the matching file is returned.
    let partial = extract_file_patch(TYPE_CHANGE_PATCH, &paths(&["nope.rs", "z.txt"]), None);
    assert!(partial.matched);
    assert!(!partial.patch.contains("b/link"));

    // Requested order does not change the patch order.
    let both = extract_file_patch(TYPE_CHANGE_PATCH, &paths(&["link", "z.txt"]), None);
    assert_eq!(both.patch, TYPE_CHANGE_PATCH.trim_end());

    for (patch, targets) in [
        (TYPE_CHANGE_PATCH, paths(&[])),
        (TYPE_CHANGE_PATCH, paths(&["  "])),
        ("@@ -1 +1 @@\n-a\n+b", paths(&["a.rs"])),
        ("", paths(&["a.rs"])),
    ] {
        assert!(!extract_file_patch(patch, &targets, None).matched);
    }
}

#[test]
fn extract_file_patch_does_not_match_a_same_named_file_elsewhere() {
    let patch = "diff --git a/packages/app/index.ts b/packages/app/index.ts\n--- a/packages/app/index.ts\n+++ b/packages/app/index.ts\n@@ -1 +1 @@\n-a\n+b\n";
    let matched = |target: &str, root: Option<&str>| {
        extract_file_patch(patch, &[target.to_owned()], root).matched
    };
    // The root and the absolute path say exactly which file is meant.
    assert!(!matched("/repo/index.ts", Some("/repo")));
    assert!(!matched("/repo/other/index.ts", Some("/repo/other")));
    assert!(matched("/repo/packages/app/index.ts", Some("/repo")));
    // A workspace inside the repository still finds its repository-relative patch path.
    assert!(matched(
        "/repo/packages/app/index.ts",
        Some("/repo/packages/app")
    ));
    assert!(matched("/repo/packages/app/index.ts", None));
    // A relative path can start at any folder, so its trailing part decides.
    assert!(matched("app/index.ts", Some("/repo")));
}

#[test]
fn extract_file_patch_refuses_two_candidates_inside_the_workspace() {
    let section = |path: &str| {
        format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-a\n+b\n")
    };
    let both = section("package.json") + &section("packages/app/package.json");
    let target = ["/repo/packages/app/package.json".to_owned()];
    // The repository root is unknown, so either file could be the requested one.
    assert!(!extract_file_patch(&both, &target, Some("/repo/packages/app")).matched);
    let exact = extract_file_patch(&both, &target, Some("/repo"));
    assert!(exact.matched);
    assert_eq!(exact.patch, section("packages/app/package.json").trim_end());

    // Windows drive letters compare without case.
    let drive = "--- c:/repo/a.ts\n+++ c:/repo/a.ts\n@@ -1 +1 @@\n-a\n+b\n";
    let target = ["C:\\repo\\a.ts".to_owned()];
    assert!(extract_file_patch(drive, &target, Some("C:\\repo")).matched);
}

#[test]
fn plain_patch_split_ignores_header_lookalikes_inside_a_hunk() {
    let first = "Index: a.sql\n=====\n--- a/a.sql\n+++ b/a.sql\n@@ -1,2 +1,2 @@\n--- old note\n+++ new note\n ctx\n@@ -9 +9 @@\n-x\n+y";
    let second = "Index: b.sql\n=====\n--- a/b.sql\n+++ b/b.sql\n@@ -1 +1 @@\n-1\n+2";
    let patch = format!("{first}\n{second}\n");
    for (path, section) in [("a.sql", first), ("b.sql", second)] {
        let found = extract_file_patch(&patch, &[path.to_owned()], None);
        assert!(found.matched, "{path}");
        assert_eq!(found.patch, section);
    }
}

#[test]
fn extract_file_patch_splits_a_plain_patch_by_file() {
    let patch = "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a1\n+a2\n--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n--- not a header\n+b2\n";
    let first = extract_file_patch(patch, &["a.rs".to_owned()], None);
    assert!(first.matched);
    assert_eq!(first.patch, "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-a1\n+a2");
    let second = extract_file_patch(patch, &["b.rs".to_owned()], None);
    assert!(second.matched);
    assert!(second.patch.starts_with("--- a/b.rs") && second.patch.ends_with("+b2"));
    assert!(!extract_file_patch(patch, &["c.rs".to_owned()], None).matched);
}

#[test]
fn extract_file_patch_prefers_the_current_name_over_a_rename_source() {
    let patch = concat!(
        "diff --git a/a.rs b/b.rs\nrename from a.rs\nrename to b.rs\n",
        "diff --git a/a.rs b/a.rs\nnew file mode 100644\n--- /dev/null\n+++ b/a.rs\n@@ -0,0 +1 @@\n+fresh\n",
    );
    let current = extract_file_patch(patch, &["a.rs".to_owned()], None);
    assert!(current.matched);
    assert!(current.patch.contains("+fresh"));
    assert!(!current.patch.contains("rename from"));

    let only_rename = patch.split("diff --git a/a.rs b/a.rs").next().unwrap();
    let source = extract_file_patch(only_rename, &["a.rs".to_owned()], None);
    assert!(source.matched);
    assert!(source.patch.contains("rename from a.rs"));
}

fn ledger_reply(scope: Option<Value>) -> String {
    let bucket = json!({
        "totals": { "eventCount": 1, "totalTokens": 5000, "effectiveCostUsd": 0.15 },
        "byProvider": [{ "provider": "codex", "aggregate": { "totalTokens": 5000 } }]
    });
    let mut reply = json!({
        "usageLedger": { "today": bucket, "week7d": bucket, "month30d": bucket, "all": bucket }
    });
    if let Some(scope) = scope {
        reply["usageLedgerScope"] = scope;
    }
    reply.to_string()
}

type UsageParser =
    fn(&str, &str, &str, &str, &str, i64) -> Result<PeerScopedUsageResult, UsageOmittedError>;

fn parse_usage(parser: UsageParser, raw: &str) -> PeerScopedUsageResult {
    parser(
        "node-1",
        "Studio",
        raw,
        "2026-12-16",
        "2026-12-22",
        1_797_897_600_000,
    )
    .unwrap()
}

#[test]
fn direct_machine_usage_needs_no_scope_but_a_relayed_reply_does() {
    for raw in [
        ledger_reply(None),
        ledger_reply(Some(Value::Null)),
        format!(r#"{{"value":{}}}"#, ledger_reply(None)),
    ] {
        let direct = parse_usage(parse_direct_machine_usage_payload, &raw);
        assert_eq!(direct.status, PeerScopedUsageStatus::Ready, "{raw}");
        assert_eq!(direct.peer_node_id, "node-1");
        let summary = direct.summary.expect("ledger summary");
        assert_eq!(summary.label, "Studio");
        assert_eq!(summary.totals.total_tokens, 5000);
    }

    // An older relay drops the machine and answers with its own ledger.
    let relayed = parse_usage(parse_peer_scoped_usage_payload, &ledger_reply(None));
    assert_eq!(relayed.status, PeerScopedUsageStatus::Unsupported);
    assert!(relayed.summary.is_none());
}

#[test]
fn direct_machine_usage_still_obeys_a_scope_and_refuses_a_broken_ledger() {
    let unreachable = json!({
        "machines": [{ "machine": { "nodeId": "node-1", "name": "Studio" }, "status": "unreachable" }]
    });
    let scoped = parse_usage(
        parse_direct_machine_usage_payload,
        &ledger_reply(Some(unreachable)),
    );
    assert_eq!(scoped.status, PeerScopedUsageStatus::Unreachable);
    assert!(scoped.summary.is_none());

    for raw in ["", "[]", "{}", r#"{"usageLedger":{"today":{}}}"#] {
        let broken = parse_usage(parse_direct_machine_usage_payload, raw);
        assert_eq!(broken.status, PeerScopedUsageStatus::Failed, "{raw}");
        assert!(broken.summary.is_none());
    }
}

#[test]
fn turn_item_summary_keeps_the_fields_native_parsers_read() {
    let tool = parse_turn_item_summary_json(
        &json!({
            "type": "dynamic_tool", "id": "t1", "toolName": "fetch", "status": "Running",
            "toolSummary": "Fetched 1 page",
            "output": { "content": [
                { "type": "text", "text": "Done." },
                { "type": "resource_link", "uri": "https://goat.si/doc", "title": "Doc" }
            ] }
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(tool.status.as_deref(), Some("running"));
    assert_eq!(tool.tool_summary.as_deref(), Some("Fetched 1 page"));
    assert_eq!(tool.output_text.as_deref(), Some("Done."));
    assert_eq!(
        tool.full_output_text.as_deref(),
        Some("Done.\nhttps://goat.si/doc")
    );
    assert!(tool.screen_cell.is_none());

    // An omitted output has no text of its own, only labels.
    let omitted = parse_turn_item_summary_json(
        r#"{"type":"dynamic_tool","toolName":"wait","outputOmitted":true,"toolSummary":"Waited","outputMeta":{"settle":{"reason":"Page settled"}}}"#,
    )
    .unwrap();
    assert_eq!(omitted.full_output_text, None);
    assert_eq!(omitted.output_text.as_deref(), Some("Waited"));
    assert_eq!(omitted.output_meta_summary.as_deref(), Some("Page settled"));

    let search = parse_turn_item_summary_json(
        r#"{"type":"web_search","patterns":["rust uniffi","swift"],"results":[{"title":"A","url":"https://a.dev"}]}"#,
    )
    .unwrap();
    assert_eq!(search.search_patterns, vec!["rust uniffi", "swift"]);
    assert_eq!(search.full_output_text, search.output_text);

    let command = parse_turn_item_summary_json(
        r#"{"type":"command_execution","status":"completed","input":"pwd","output":"/tmp"}"#,
    )
    .unwrap();
    assert_eq!(command.full_output_text.as_deref(), Some("/tmp"));
    assert_eq!(command.status.as_deref(), Some("completed"));
}

fn hydrate_cell(item: Value) -> ScreenCellDetail {
    parse_get_turn_item_response_json(&json!({ "turnItem": item }).to_string(), None)
        .unwrap()
        .screen_cell
        .expect("screen cell")
}

#[test]
fn screen_cell_item_carries_the_merged_native_fields() {
    let item = json!({
        "id": "sc-1", "type": "screen_cell", "title": "Check the invoice", "status": "completed",
        "cellStatus": "deadline", "action": "observe", "engine": "builtin",
        "engineChoice": { "engine": "builtin", "reason": "Default on this Mac" },
        "durationMs": 61_500, "error": { "message": "Timed out at run (/app/x.js:1)" },
        "images": [
            { "attachmentId": "shot-1", "mimeType": "image/jpeg", "width": 640, "height": 400, "byteLen": 9 },
            { "attachmentId": "shot-1" }, { "attachmentId": "../escape" }
        ],
        "receipts": [
            { "action": "click", "target": "Pay", "verdict": "confirmed", "summary": "ok" },
            "Scrolled down"
        ]
    });
    let cell = hydrate_cell(item.clone());
    assert_eq!(cell.title, "Check the invoice");
    assert!(!cell.uses_action_fallback_title);
    assert_eq!(cell.action, "observe");
    assert_eq!(cell.status, ScreenCellStatus::Failed);
    assert_eq!(cell.reported_status.as_deref(), Some("deadline"));
    assert_eq!(cell.duration_ms, Some(61_500));
    assert_eq!(cell.duration_label.as_deref(), Some("1m 2s"));
    assert_eq!(cell.engine.as_deref(), Some("builtin"));
    assert_eq!(cell.engine_label.as_deref(), Some("Browser"));
    assert_eq!(cell.engine_reason.as_deref(), Some("Default on this Mac"));
    assert_eq!(cell.target_kind, Some(ScreenCellTargetKind::Browser));
    assert_eq!(cell.activity_label.as_deref(), Some("Read"));
    assert_eq!(cell.diagnostic_note.as_deref(), Some("Timed out"));
    assert_eq!(
        cell.images,
        vec![ScreenCellImage {
            attachment_id: "shot-1".to_owned(),
            mime_type: "image/jpeg".to_owned(),
            width: 640,
            height: 400,
            byte_len: Some(9),
        }]
    );
    assert_eq!(cell.receipts.len(), 2);
    assert_eq!(cell.receipts[0].status.as_deref(), Some("confirmed"));
    assert_eq!(cell.receipts[1].action, "Scrolled down");

    let summary = parse_turn_item_summary_json(&item.to_string()).unwrap();
    assert_eq!(summary.screen_cell, Some(cell));

    // A cell with nothing to list still reports its state, so a row can be updated from it.
    let empty = parse_get_turn_item_response_json(
        r#"{"turnItem":{"title":"Open mail","body":{"type":"screen_cell","action":"open","cellStatus":"completed","images":[]}}}"#,
        None,
    )
    .unwrap();
    assert_eq!(empty.status, HydratedTurnItemStatus::Empty);
    let cell = empty.screen_cell.expect("cell without output");
    assert_eq!(cell.title, "Open mail");
    assert_eq!(cell.status, ScreenCellStatus::Completed);
}

#[test]
fn screen_run_tool_becomes_a_cell_and_adds_its_screenshots() {
    let reply = json!({ "turnItem": { "body": {
        "type": "dynamic_tool", "toolName": "mcp__goat__goat_screen_run", "status": "completed",
        "input": { "arguments": { "url": "https://user@evil.test/x" } },
        "output": {
            "content": [{ "type": "text", "text": "done" }],
            "structuredContent": {
                "images": [{ "attachmentId": "shot-9" }],
                "url": "https://goat.si/billing?tab=1",
                "screenRun": {
                    "status": "completed", "durationMs": 1_250, "action": "mixed",
                    "calls": [{ "method": "open_tab" }, { "method": "click", "subject": { "label": "Pay" } }]
                }
            }
        }
    } } });
    let detail = parse_get_turn_item_response_json(&reply.to_string(), None).unwrap();
    assert_eq!(detail.output_text.as_deref(), Some("done"));
    assert_eq!(detail.images.len(), 1);
    assert_eq!(detail.images[0].attachment_id.as_deref(), Some("shot-9"));
    let cell = detail.screen_cell.expect("screen run cell");
    assert!(cell.uses_action_fallback_title);
    assert_eq!(cell.title, "Run browser step");
    assert_eq!(cell.target_label.as_deref(), Some("goat.si"));
    assert_eq!(cell.activity_label.as_deref(), Some("Clicked"));
    assert_eq!(cell.action_count, Some(2));
    assert_eq!(cell.duration_label.as_deref(), Some("1.2 s"));
    assert_eq!(cell.receipts[1].target.as_deref(), Some("Pay"));
    assert_eq!((cell.images[0].width, cell.images[0].height), (1280, 800));

    // Another tool is never a cell, unless the caller already shows the row as one.
    let other = r#"{"turnItem":{"body":{"type":"dynamic_tool","toolName":"fetch","input":{"action":"open"},"output":"x"}}}"#;
    let plain = parse_get_turn_item_response_json(other, None).unwrap();
    assert!(plain.screen_cell.is_none());
    let forced = parse_get_turn_item_response_json(other, Some("screen_cell")).unwrap();
    assert_eq!(forced.screen_cell.expect("known cell").action, "open");
    let legacy = other.replace("dynamic_tool", "tool_call");
    let forced = parse_get_turn_item_response_json(&legacy, Some("screen_cell")).unwrap();
    assert!(forced.screen_cell.is_some());
    let bare_name = r#"{"type":"dynamic_tool","toolName":"goat_screen_run","output":"x"}"#;
    assert!(
        parse_turn_item_summary_json(bare_name)
            .unwrap()
            .screen_cell
            .is_none()
    );
}

#[test]
fn screen_run_without_a_cell_status_uses_the_tool_outcome() {
    let status = |extra: Value| {
        let mut item =
            json!({ "type": "dynamic_tool", "toolName": "screen_run", "status": "completed" });
        for (key, value) in extra.as_object().unwrap() {
            item[key] = value.clone();
        }
        hydrate_cell(item).status
    };
    assert_eq!(status(json!({})), ScreenCellStatus::Completed);
    assert_eq!(status(json!({ "isError": true })), ScreenCellStatus::Failed);
    assert_eq!(
        status(json!({ "outputMeta": { "isError": true } })),
        ScreenCellStatus::Failed
    );
    assert_eq!(status(json!({ "exitCode": 2 })), ScreenCellStatus::Failed);
    assert_eq!(
        status(json!({ "status": "waiting" })),
        ScreenCellStatus::Running
    );
    assert_eq!(
        status(json!({ "status": "declined" })),
        ScreenCellStatus::Blocked
    );
    assert_eq!(
        status(json!({ "status": "interrupted" })),
        ScreenCellStatus::Cancelled
    );
    // The cell's own status wins, also when it only survives in the compact metadata.
    assert_eq!(
        status(
            json!({ "outputOmitted": true, "outputMeta": { "screenRun": { "status": "stopped" } } })
        ),
        ScreenCellStatus::Cancelled
    );
}

#[test]
fn screen_cell_text_never_carries_secrets_or_internals() {
    let unsafe_texts = [
        "password: hunter2",
        "passwd=hunter2",
        "secret: hunter2",
        "pass\u{200b}word: hunter2",
        "api-key=abcd",
        "apikey: abcd",
        "Authorization : Basic",
        "typed_text=hello",
        "--trace-auth-token=zzz",
        "sent \"token\": \"abc\" to it",
        "Bearer abcdefgh12",
        "key sk-abcdefghij1234",
        "ghp_abcdefghij1234",
        "xoxb-1234567890-abc",
        "AKIAABCDEFGHIJKL",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIx",
        "{\"a\": 1}",
        "[1, 2]",
        "{\"cut\": \"off",
        "goat_screen_run finished",
        "structuredContent missing",
        "screen_cell row",
        "dynamic_tool row",
        "turn_item row",
        "tool_call row",
        "cua_driver crashed",
        "cua-driver crashed",
    ];
    for raw in unsafe_texts {
        let cell = hydrate_cell(json!({
            "type": "screen_cell", "title": raw, "action": raw, "cellStatus": "failed", "engine": raw,
            "engineChoice": { "engine": "builtin", "reason": raw },
            "appName": raw, "url": format!("https://goat.si/?q={raw}"),
            "error": { "message": raw },
            "receipts": [{ "action": "click", "target": raw, "verdict": raw, "summary": raw }, raw]
        }));
        assert!(cell.uses_action_fallback_title, "{raw}");
        assert_eq!(cell.title, "Run browser step", "{raw}");
        assert_eq!(cell.action, "run", "{raw}");
        assert_eq!(cell.engine_reason, None, "{raw}");
        assert_eq!(
            cell.diagnostic_note.as_deref(),
            Some("Step could not be completed."),
            "{raw}"
        );
        assert_eq!(cell.receipts.len(), 1, "{raw}");
        let receipt = &cell.receipts[0];
        assert_eq!(
            (&receipt.target, &receipt.status, &receipt.detail),
            (&None, &None, &None),
            "{raw}"
        );
        assert!(!format!("{cell:?}").contains(raw), "{raw}");
    }

    for safe in [
        "Reset the tokenizer",
        "Ask-me page",
        "Compare akia trees",
        "Open the secret garden",
    ] {
        let cell = hydrate_cell(json!({ "type": "screen_cell", "title": safe }));
        assert_eq!(cell.title, safe);
    }

    let host = |url: &str| hydrate_cell(json!({ "type": "screen_cell", "url": url })).target_label;
    assert_eq!(host("https://goat.si/a?b=c").as_deref(), Some("goat.si"));
    assert_eq!(host("https://me:pw@goat.si/"), None);
    assert_eq!(host("https://goat.si/?token=abc"), None);
    assert_eq!(host("file:///etc/passwd"), None);

    // A dump stays hidden when its closing bracket is far past the scanned prefix.
    let array = json!(vec![12_345; 2_000]).to_string();
    let block = format!("{{ {} }}", "k = v; ".repeat(2_000));
    for dump in [array, block] {
        let cell = hydrate_cell(json!({
            "type": "screen_cell", "title": dump, "cellStatus": "failed", "error": dump
        }));
        assert!(cell.uses_action_fallback_title);
        assert_eq!(
            cell.diagnostic_note.as_deref(),
            Some("Step could not be completed.")
        );
    }

    let long = "word ".repeat(2_000);
    let cell = hydrate_cell(
        json!({ "type": "screen_cell", "title": format!("A\tb\u{2014}c {long}\nsecond line") }),
    );
    assert!(cell.title.starts_with("A b - c word"));
    assert!(cell.title.ends_with('…') && cell.title.chars().count() <= 120);

    for (raw, shown) in [
        ("Click failed at tap (/a/b.js:1:2)", "Click failed"),
        ("Click failed at /usr/lib/x", "Click failed"),
        ("Click failed at C:\\app\\x", "Click failed"),
        ("Looked at the page", "Looked at the page"),
    ] {
        let cell =
            hydrate_cell(json!({ "type": "screen_cell", "cellStatus": "failed", "error": raw }));
        assert_eq!(cell.diagnostic_note.as_deref(), Some(shown), "{raw}");
    }
}
