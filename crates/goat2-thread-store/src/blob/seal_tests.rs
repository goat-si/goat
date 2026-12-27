use super::*;
use serde_json::json;

/// Review r2 P0: a quoted secret whose closing quote is megabytes away is still redacted, at
/// the kept end of a command and the kept start of a dynamic tool (an 8 MiB partial read kept
/// both).
#[test]
fn a_secret_far_from_its_closing_quote_is_redacted() {
    let filler = "a".repeat(9 * 1024 * 1024);
    let command = format!("\"password\":\"{filler}TAILSECRET\"}}\nexit 1\n");
    let kept = seal_command_output(&command).unwrap();
    assert!(!kept.contains("TAILSECRET") && kept.ends_with("exit 1\n"));
    let dynamic = Value::String(format!("{{\"password\":\"HEADSECRET{filler}\"}}"));
    let kept = seal_dynamic_output(dynamic).unwrap();
    assert!(!kept.contains("HEADSECRET"), "{}", &kept[..40]);
}

/// Over the read bound nothing is kept: no text the rules did not read reaches a blob.
#[test]
fn an_output_over_the_read_bound_is_not_kept() {
    let huge = "a".repeat(TOOL_OUTPUT_READ_MAX_BYTES + 1);
    assert_eq!(seal_command_output(&huge), None);
    assert_eq!(seal_dynamic_output(json!({"out": huge})), None);
    let mut body = TurnItemBody::CommandExecution {
        input: "cat".into(),
        command_actions: None,
        output: Some(huge),
        output_omitted: None,
        output_indicates_failure: None,
        exit_code: None,
    };
    seal_tool_output(&mut body);
    assert!(matches!(
        body,
        TurnItemBody::CommandExecution {
            output: None,
            output_omitted: Some(true),
            ..
        }
    ));
    let at_bound = "a ".repeat(TOOL_OUTPUT_READ_MAX_BYTES / 4);
    assert!(seal_command_output(&at_bound).is_some());
}

/// A command keeps its end (v1 CommandOutputHub): the marker first and inside the cap, the tail
/// from a line start, on a character boundary; resealing changes nothing.
#[test]
fn a_long_command_keeps_its_end() {
    let lines: String = (0..60_000).map(|n| format!("line {n} 가😀\n")).collect();
    let sealed = seal_command_output(&lines).unwrap();
    assert!(
        sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
        "{}",
        sealed.len()
    );
    assert!(sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - LINE_START_BYTES - 64);
    let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
    assert!(lines.ends_with(tail) && tail.starts_with("line "));
    assert!(lines[..lines.len() - tail.len()].ends_with('\n'));
    assert_eq!(seal_command_output(&sealed).unwrap(), sealed);
    // One long line: cut on a character boundary.
    let long = "가".repeat(200_000);
    let sealed = seal_command_output(&long).unwrap();
    let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
    assert!(
        sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES && sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - 4
    );
    assert!(tail.chars().all(|c| c == '가'));
    assert_eq!(seal_command_output(&sealed).unwrap(), sealed);
}

/// Engines that keep a command's end (Codex: this marker; ACP: its own) hand the store a tail
/// of at most 256 KiB, which stays as it is; one over the cap (a tail plus a marker) is cut
/// again to its end, with one marker.
#[test]
fn an_engine_kept_tail_keeps_its_end() {
    let body = |n: usize| -> String {
        (0..)
            .map(|i| format!("row {i}\n"))
            .take_while({
                let mut len = 0;
                move |l: &String| {
                    len += l.len();
                    len <= n
                }
            })
            .collect()
    };
    let codex = format!(
        "{TOOL_OUTPUT_EARLIER_MARKER}{}",
        body(TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_EARLIER_MARKER.len())
    );
    assert_eq!(seal_command_output(&codex).unwrap(), codex);
    let acp_marker = "[Earlier output truncated]\n\n";
    let acp = format!(
        "{acp_marker}{}",
        body(TOOL_OUTPUT_BLOB_MAX_BYTES - acp_marker.len())
    );
    assert_eq!(seal_command_output(&acp).unwrap(), acp);
    let over = format!("{acp_marker}{}", body(TOOL_OUTPUT_BLOB_MAX_BYTES));
    let sealed = seal_command_output(&over).unwrap();
    assert!(sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
    let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
    assert!(over.ends_with(tail) && !tail.contains(acp_marker));
}

#[test]
fn sealing_a_sealed_output_changes_nothing() {
    for output in [
        "short Authorization: Bearer abc.def.ghi".to_owned(),
        "x".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES + 10),
        "y ".repeat(4 * 1024 * 1024),
    ] {
        let once = seal_command_output(&output).unwrap();
        assert!(once.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
        assert_eq!(seal_command_output(&once).unwrap(), once);
    }
    for output in [
        json!({"token": "a", "Authorization": "b", "list": ["Bearer abcdefgh12345678"]}),
        json!({"big": "\"".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES)}),
        json!(["z".repeat(300_000)]),
    ] {
        let once = seal_dynamic_output(output).unwrap();
        assert!(once.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES, "{}", once.len());
        let parsed: Value = serde_json::from_str(&once).unwrap();
        assert_eq!(seal_dynamic_output(parsed).unwrap(), once);
    }
}

/// Lane A review P1: a cut start made only of characters JSON escapes (two bytes for a quote or
/// a backslash, six for a control character) still fits, parses and seals again unchanged.
#[test]
fn a_cut_of_escaped_characters_fits_and_parses() {
    for unit in ["\"", "\\", "\u{1}"] {
        let output = Value::String(unit.repeat(300_000));
        let mut body = TurnItemBody::DynamicTool {
            tool_name: None,
            input: Value::Null,
            output: Some(output.clone()),
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        };
        seal_tool_output(&mut body);
        let sealed = seal_dynamic_output(output).unwrap();
        assert!(
            sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
            "{unit:?} {}",
            sealed.len()
        );
        assert!(
            sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - 16,
            "{unit:?} {}",
            sealed.len()
        );
        let Value::String(cut) = serde_json::from_str(&sealed).unwrap() else {
            panic!("{unit:?}: a cut output is a JSON string")
        };
        assert!(cut.ends_with(TOOL_OUTPUT_TRUNCATED_MARKER), "{unit:?}");
        let TurnItemBody::DynamicTool {
            output: Some(Value::String(pre)),
            ..
        } = &body
        else {
            panic!("{unit:?}: sealed in place")
        };
        assert_eq!(pre, &cut, "{unit:?}");
        assert_eq!(
            seal_dynamic_output(Value::String(cut)).unwrap(),
            sealed,
            "{unit:?}"
        );
    }
}

/// Seeded property check of the cut at the cap: runs of plain, multi-byte and escaped characters
/// whose escaped width lands within a few characters of the cap (where a miscount shows) always
/// give a JSON string within the cap that parses to a start of the text plus the marker.
#[test]
fn the_cut_fits_for_any_text_near_the_cap() {
    const UNITS: [&str; 9] = [
        "a", "\"", "\\", "\n", "\u{1}", "\u{1f}", "가", "😀", "\u{7f}",
    ];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let budget = TOOL_OUTPUT_BLOB_MAX_BYTES - 2 - escaped_width(TOOL_OUTPUT_TRUNCATED_MARKER);
    for case in 0..60 {
        let single = case % 3 == 0;
        let first = UNITS[next() as usize % UNITS.len()];
        // Escaped width from 12 under the budget to 12 over it.
        let target = budget - 12 + next() as usize % 25;
        let mut text = String::new();
        let mut width = 0;
        while width < target {
            let unit = if single {
                first
            } else {
                UNITS[next() as usize % UNITS.len()]
            };
            text.push_str(unit);
            width += escaped_width(unit);
        }
        let out = cut_as_json_string(&text);
        assert!(
            out.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
            "case {case}: {}",
            out.len()
        );
        assert!(
            out.len() + 6 > TOOL_OUTPUT_BLOB_MAX_BYTES || width <= budget,
            "case {case}: {}",
            out.len()
        );
        let Value::String(cut) = serde_json::from_str(&out).unwrap() else {
            panic!("case {case}: not a JSON string")
        };
        let start = cut
            .strip_suffix(TOOL_OUTPUT_TRUNCATED_MARKER)
            .expect("marker");
        assert!(text.starts_with(start), "case {case}");
    }
}

/// A string output is cut as text, not as its JSON (no added quotes or escapes; v1 cut a
/// string directly).
#[test]
fn a_long_string_output_is_cut_as_text() {
    let text = "say \"hi\"\n".repeat(40_000);
    let Value::String(cut) =
        serde_json::from_str(&seal_dynamic_output(Value::String(text.clone())).unwrap()).unwrap()
    else {
        panic!("a string")
    };
    let start = cut.strip_suffix(TOOL_OUTPUT_TRUNCATED_MARKER).unwrap();
    assert!(start.starts_with("say \"hi\"\nsay") && text.starts_with(start));
}

#[test]
fn prepare_item_scrubs_code_run_and_fail_closes_screen_run_metadata() {
    use goat2_contracts::{
        CodeRunInnerCall, CompactToolOutput, ScreenRunMeta, ScreenTargetLabel, TurnItemStatus,
    };
    let mut code_item = ItemCompleted {
        run_id: "run-1".into(),
        item: TurnItem {
            id: "item-code".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status: TurnItemStatus::Completed,
            title: Some("Fetch Bearer abcdefgh12345678".into()),
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-02T00:00:00Z".into(),
            body: TurnItemBody::DynamicTool {
                tool_name: Some("goat_run".into()),
                input: json!({}),
                output: None,
                output_omitted: Some(true),
                tool_summary: Some("Fetch Bearer abcdefgh12345678 · 1 call".into()),
                output_meta: Some(Box::new(CompactToolOutput {
                    inner_calls: Some(vec![CodeRunInnerCall {
                        path: "thread.read".into(),
                        args_summary: Some("{\"auth\":\"Bearer abcdefgh12345678\"}".into()),
                        status: "completed".into(),
                        duration_ms: Some(10u64.into()),
                        summary: Some("Bearer abcdefgh12345678".into()),
                        error_code: None,
                        parallel: None,
                        extra: Default::default(),
                    }]),
                    inner_calls_total: Some(1u64.into()),
                    ..Default::default()
                })),
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    };
    prepare_item(&mut code_item).unwrap();
    assert!(
        !code_item
            .item
            .title
            .as_deref()
            .unwrap()
            .contains("abcdefgh12345678")
    );
    let TurnItemBody::DynamicTool {
        tool_summary,
        output_meta,
        ..
    } = &code_item.item.body
    else {
        panic!("expected DynamicTool");
    };
    assert!(
        !tool_summary
            .as_deref()
            .unwrap()
            .contains("abcdefgh12345678")
    );
    let call = &output_meta
        .as_deref()
        .unwrap()
        .inner_calls
        .as_ref()
        .unwrap()[0];
    assert!(
        !call
            .args_summary
            .as_deref()
            .unwrap()
            .contains("abcdefgh12345678")
    );
    assert!(
        !call
            .summary
            .as_deref()
            .unwrap()
            .contains("abcdefgh12345678")
    );

    let mut screen_item = ItemCompleted {
        run_id: "run-1".into(),
        item: TurnItem {
            id: "item-screen".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 2,
            status: TurnItemStatus::Completed,
            title: Some("Login Bearer abcdefgh12345678".into()),
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-02T00:00:00Z".into(),
            body: TurnItemBody::DynamicTool {
                tool_name: Some("goat_screen_run".into()),
                input: Value::Null,
                output: None,
                output_omitted: None,
                tool_summary: None,
                output_meta: Some(Box::new(CompactToolOutput {
                    screen_run: Some(ScreenRunMeta {
                        cell_id: Some("cell_1".into()),
                        title: Some("Login Bearer abcdefgh12345678".into()),
                        status: Some("completed".into()),
                        action: Some("open".into()),
                        action_count: Some(2u64.into()),
                        duration_ms: Some(50u64.into()),
                        waited_ms: None,
                        steps: Some(vec!["openTab".into(), "observe".into()]),
                        targets: Some(vec![
                            ScreenTargetLabel {
                                kind: "tab".into(),
                                label: "Bearer abcdefgh12345678".into(),
                                bundle_id: None,
                                tab_id: None,
                                icon_hash: None,
                                extra: Default::default(),
                            },
                            ScreenTargetLabel {
                                kind: "tab".into(),
                                label: "example.com".into(),
                                bundle_id: None,
                                tab_id: None,
                                icon_hash: None,
                                extra: Default::default(),
                            },
                        ]),
                        error_code: None,
                        calls: None,
                        extra: Default::default(),
                    }),
                    ..Default::default()
                })),
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    };
    prepare_item(&mut screen_item).unwrap();
    assert_eq!(screen_item.item.title.as_deref(), Some("Screen tool"));
    let TurnItemBody::DynamicTool {
        tool_summary,
        output_meta,
        ..
    } = &screen_item.item.body
    else {
        panic!("expected DynamicTool");
    };
    let sr = output_meta
        .as_deref()
        .and_then(|m| m.screen_run.as_ref())
        .expect("screen_run kept with safe fields");
    assert_eq!(sr.title, None);
    let targets = sr.targets.as_ref().expect("clean target preserved");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].label, "example.com");
    assert!(
        tool_summary
            .as_deref()
            .is_some_and(|s| s.contains("example.com") && !s.contains("abcdefgh12345678"))
    );
}

#[test]
fn fit_value_keeps_persisted_image_refs_when_mixed_output_exceeds_cap() {
    let huge_text = format!(
        "Authorization: Bearer super-secret-tok-123\n{}",
        "x".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES + 4096)
    );
    let value = serde_json::json!([
        {"type": "image", "mimeType": "image/png", "attachmentId": "timg_keep1", "sizeBytes": 1234},
        {"type": "text", "text": huge_text}
    ]);
    let sealed = seal_dynamic_output(value).expect("sealed");
    assert!(
        sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
        "sealed len {} exceeded cap",
        sealed.len()
    );
    assert!(!sealed.contains("super-secret-tok-123"));
    let parsed: Value = serde_json::from_str(&sealed).expect("valid JSON");
    let blocks = parsed.as_array().expect("array preserved");
    assert_eq!(blocks[0]["type"], "image");
    assert_eq!(blocks[0]["mimeType"], "image/png");
    assert_eq!(blocks[0]["attachmentId"], "timg_keep1");
    assert_eq!(blocks[1]["type"], "text");
    assert!(
        blocks[1]["text"]
            .as_str()
            .unwrap()
            .ends_with(TOOL_OUTPUT_TRUNCATED_MARKER)
    );
}

fn sent_item(tool_name: &str, output: Value) -> ItemCompleted {
    ItemCompleted {
        run_id: "run-1".into(),
        item: TurnItem {
            id: "item-send".into(),
            thread_id: "thr-1".into(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 1,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-23T00:00:00Z".into(),
            body: TurnItemBody::DynamicTool {
                tool_name: Some(tool_name.into()),
                input: json!({ "path": "thread.send" }),
                output: Some(output),
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            },
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    }
}

fn sent_rows(item: &ItemCompleted) -> Option<Vec<goat2_contracts::CompactThreadEntry>> {
    let TurnItemBody::DynamicTool { output_meta, .. } = &item.item.body else {
        panic!("a tool item");
    };
    output_meta.as_ref()?.threads.clone()
}

/// A send's line says whom it reached and what it said after its output has left it.
#[test]
fn a_send_keeps_its_target_and_preview_on_the_line() {
    let result = json!({ "status": "ok", "value": {
        "threadId": "thr_b", "inputId": "in_1", "messageId": "in_1", "host": "studio",
        "title": "GOAT", "targetKind": "bot", "targetBotId": "bot_1", "targetBotName": "GOAT",
        "messagePreview": "배포 확인해줘 🐐",
    }});
    let mut item = sent_item(
        "mcp__goat__goat_call",
        json!([{ "type": "text", "text": result.to_string() }]),
    );
    prepare_item(&mut item).unwrap();
    let line = serde_json::to_value(&item).unwrap();
    assert_eq!(line["item"]["outputOmitted"], true);
    assert_eq!(
        line["item"]["outputMeta"]["threads"],
        json!([{
            "threadId": "thr_b", "messageId": "in_1", "host": "studio", "title": "GOAT",
            "threadKind": "bot", "botId": "bot_1", "botName": "GOAT",
            "messagePreview": "배포 확인해줘 🐐",
        }])
    );
    let once = line;
    prepare_item(&mut item).unwrap();
    assert_eq!(serde_json::to_value(&item).unwrap(), once);
}

/// Labels and preview lose secrets before they are cut, so a token on the cut leaves no piece.
#[test]
fn a_send_row_keeps_no_secret_and_at_most_160_characters() {
    let token = format!("sk-{}", "Ab3dE6gH".repeat(6));
    let lead = "가🐐".repeat(75);
    let mut item = sent_item(
        "goat.goat_call",
        json!({
            "threadId": "thr_b",
            "title": format!("key {token}"),
            "targetKind": "bot",
            "targetBotId": "bot_1",
            "targetBotName": format!("bot {token}"),
            "messagePreview": format!("{lead} {token}\n{}", "끝".repeat(200)),
        }),
    );
    let mut events = vec![LogEvent::ItemCompleted(Box::new(item.clone()))];
    seal_tool_outputs(&mut events);
    prepare_item(&mut item).unwrap();
    for kept in [
        serde_json::to_string(&item).unwrap(),
        serde_json::to_string(&events).unwrap(),
    ] {
        assert!(!kept.contains("sk-Ab3"), "{kept}");
    }
    let row = &sent_rows(&item).unwrap()[0];
    let preview = row.message_preview.as_deref().unwrap();
    assert!(preview.chars().count() <= MESSAGE_PREVIEW_MAX_CHARS);
    assert!(preview.starts_with("가🐐") && !preview.contains('\n'));
    assert_eq!(row.bot_id.as_deref(), Some("bot_1"));
}

/// Another server's tool, a failed send and an older result keep the line they had.
#[test]
fn only_a_labelled_send_of_goats_own_gets_a_row() {
    let labelled = json!({ "threadId": "thr_b", "messagePreview": "hi" });
    for (tool, output) in [
        ("mcp__other__goat_thread_send", labelled.clone()),
        ("goat.goat_call", json!({ "threadId": "thr_b" })),
        (
            "goat.goat_call",
            json!({ "isError": true, "content": labelled }),
        ),
    ] {
        let mut item = sent_item(tool, output);
        prepare_item(&mut item).unwrap();
        assert_eq!(sent_rows(&item), None, "{tool}");
    }
}
