use super::*;
use goat2_contracts::{ContentStreamKind, ProviderFailureClass, ProviderRequestKind};
use goat2_engine_api::TurnOutcome;
use serde_json::json;

const SECRET: &str = "sk-proj-SECRET123";

fn run(records: &[Value]) -> Vec<EngineEvent> {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    let mut out = Vec::new();
    for record in records {
        out.extend(t.translate(record, "turn"));
    }
    out.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));
    out
}

// Pi's error text can quote a key; no Pi error or errorMessage text reaches an event.
#[test]
fn pi_error_text_never_reaches_events() {
    let leak = format!("upstream said: Bearer {SECRET} was refused");
    let cases = [
        vec![
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":leak}}),
        ],
        vec![json!({"type":"agent_error","error":leak})],
        vec![
            json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":1,"errorMessage":leak}),
            json!({"type":"auto_retry_end","success":true,"attempt":2}),
        ],
        vec![
            json!({"type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":1,"errorMessage":leak}),
            json!({"type":"auto_retry_end","success":false,"attempt":2,"finalError":leak}),
        ],
        vec![
            json!({"type":"extension_error","extensionPath":"/x/ext.ts","event":"tool_call","error":leak}),
        ],
        vec![
            json!({"type":"compaction_start","reason":"manual"}),
            json!({"type":"compaction_end","reason":"manual","result":null,"errorMessage":leak}),
        ],
        vec![
            json!({"type":"tool_execution_start","toolCallId":"sub","toolName":"subagent","args":{}}),
            json!({"type":"tool_execution_end","toolCallId":"sub","toolName":"subagent","isError":true,"result":{"details":{"results":[{"agent":"worker","task":"t","finished":true,"stopReason":"error","errorMessage":leak,"stderr":leak}]}}}),
        ],
    ];
    for records in cases {
        let events = run(&records);
        assert!(!events.is_empty(), "{records:?}");
        assert!(
            !format!("{events:?}").contains("SECRET123"),
            "{records:?} -> {events:?}"
        );
    }
}

fn run_as(driver: &'static str, records: &[Value]) -> Vec<EngineEvent> {
    let mut t = Translator::new(
        ThreadId::from("test"),
        "session".into(),
        driver,
        "pi".into(),
    );
    let mut out = Vec::new();
    for record in records {
        out.extend(t.translate(record, "turn"));
    }
    out
}

// A failed subagent tool's result is the child's error text: the parent item shows the
// tool, its input and a fixed sentence, never that text.
#[test]
fn failed_subagent_parent_item_never_copies_pi_error_text() {
    for (driver, tool) in [("pi", "subagent"), ("omo", "task")] {
        let events = run_as(
            driver,
            &[
                json!({"type":"tool_execution_start","toolCallId":"sub","toolName":tool,"args":{"task":"fix it"}}),
                json!({"type":"tool_execution_end","toolCallId":"sub","toolName":tool,"isError":true,"result":{
                    "content":[{"type":"text","text":format!("401 Incorrect API key provided: {SECRET}")}],
                    "structuredContent":{"error":format!("Bearer {SECRET}")},
                    "details":{"results":[{"agent":"worker","task":"fix it","finished":true,"stopReason":"error","errorMessage":SECRET}]}
                }}),
            ],
        );
        assert!(
            !format!("{events:?}").contains("SECRET123"),
            "{driver}: {events:?}"
        );
        let parent = events.iter().find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::DynamicTool {
                    tool_name,
                    input,
                    output,
                    ..
                } if tool_name.as_deref() == Some(tool) => {
                    Some((item.status.clone(), input.clone(), output.clone()))
                }
                _ => None,
            },
            _ => None,
        });
        let (status, input, output) =
            parent.unwrap_or_else(|| panic!("{driver}: no parent item in {events:?}"));
        assert_eq!(status, TurnItemStatus::Failed);
        assert_eq!(input, json!({"task":"fix it"}));
        assert_eq!(
            output,
            Some(Value::String(format!(
                "{} sign-in required: the provider rejected the credentials.",
                if driver == "omo" { "OmO" } else { "Pi" }
            )))
        );
    }
}

// An extension error is the fixed "Pi extension failed.": the extension path and event name
// come from Pi and can carry a credential, even a short hyphenated one.
#[test]
fn extension_error_is_fixed_text_without_path_or_event() {
    for (path, event) in [
        ("/x/pass-1234-abcd-5678.ts", "tool_call"),
        ("/x/goat-mcp.ts", "pass-1234-abcd-5678"),
        ("/x/pass-1234-abcd-5678/index.ts", "session_start"),
        ("/x/goat-mcp.ts", "Bearer sk-proj-SECRET123"),
    ] {
        let events = run(&[
            json!({"type":"extension_error","extensionPath":path,"event":event,"error":"boom"}),
        ]);
        let text = format!("{events:?}");
        assert!(
            !text.contains("pass-1234")
                && !text.contains("SECRET123")
                && !text.contains("goat-mcp"),
            "{path} {event}: {events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { failure, .. } if failure.message == "Pi extension failed."))),
            "{events:?}"
        );
    }
}

// Clear provider failures become a fixed sentence and class, as the helper's failures.ts.
#[test]
fn pi_model_errors_are_classified_with_fixed_text() {
    for (text, reason, class, auth) in [
        (
            format!("401 Incorrect API key provided: {SECRET}"),
            "Pi sign-in required: the provider rejected the credentials.",
            ProviderFailureClass::ProviderError,
            true,
        ),
        (
            format!("429 rate limit exceeded for {SECRET}"),
            "Pi usage limit reached.",
            ProviderFailureClass::UsageLimit,
            false,
        ),
        (
            format!("402 Payment Required: insufficient credits ({SECRET})"),
            "Pi stopped: the provider account needs billing or credits.",
            ProviderFailureClass::ProviderError,
            false,
        ),
        (
            format!("The model {SECRET}-x does not exist"),
            "Pi stopped: the selected model was not found.",
            ProviderFailureClass::ProviderError,
            false,
        ),
        (
            format!("something odd {SECRET}"),
            "Pi reported a model error.",
            ProviderFailureClass::ProviderError,
            false,
        ),
    ] {
        let events = run(&[
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":text}}),
        ]);
        assert!(
            events.iter().any(|e| matches!(e, EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason: r }, .. } if r == reason)),
            "{text}: {events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if matches!(&item.body, TurnItemBody::Error { failure, .. } if failure.class == class && failure.message == reason))),
            "{text}: {events:?}"
        );
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, EngineEvent::AuthRequired { .. })),
            auth,
            "{text}: {events:?}"
        );
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, EngineEvent::AccountSignal { .. })),
            auth || class == ProviderFailureClass::UsageLimit || reason.contains("billing"),
            "{text}: {events:?}"
        );
        assert!(!format!("{events:?}").contains("SECRET123"));
    }
}

#[test]
fn translator_redacts_split_deltas_and_tool_payloads_without_dropping_normal_text() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into())
        .with_secrets([
            "sk-ext-secret-999".to_owned(),
            "Bearer http-tok-88888".to_owned(),
            "http-tok-88888".to_owned(),
        ]);
    let mut events = Vec::new();
    // Split a secret across two text_delta chunks and leave a partial non-matching prefix ("sk") at the end.
    events.extend(t.translate(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"hello sk-ext-"}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"secret-999 and sk"}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"hello sk-ext-secret-999 and sk"}}),
        "turn",
    ));
    // Tool input + output containing external HTTP secret.
    events.extend(t.translate(
        &json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"mcp__linear__search","args":{"header":"Bearer http-tok-88888"}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"tool_execution_end","toolCallId":"c1","isError":false,"result":{"content":[{"type":"text","text":"seen http-tok-88888"}],"details":{"server":"linear","tool":"search"}}}),
        "turn",
    ));
    // R2-P1-3: Early-return branches (`tool_execution_update` CommandOutput deltas and
    // `SubagentUpdate` payloads) must also flow through `apply_redaction`.
    events.extend(t.translate(
        &json!({"type":"tool_execution_start","toolCallId":"bash-1","toolName":"bash","args":{"command":"echo"}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"tool_execution_update","toolCallId":"bash-1","partialResult":{"content":[{"type":"text","text":"out sk-ext-"}]}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"tool_execution_update","toolCallId":"bash-1","partialResult":{"content":[{"type":"text","text":"out sk-ext-secret-999 done"}]}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"tool_execution_start","toolCallId":"sub-1","toolName":"subagent","args":{"agent":"worker"}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({
            "type":"tool_execution_update",
            "toolCallId":"sub-1",
            "partialResult":{
                "content":[{"type":"text","text":"sub http-tok-88888"}],
                "details":{
                    "results":[{
                        "agent":"worker sk-ext-secret-999",
                        "task":"check http-tok-88888",
                        "exitCode":-1,
                        "messages":[{"role":"assistant","content":[{"type":"text","text":"progress http-tok-88888"}]}]
                    }]
                }
            }
        }),
        "turn",
    ));
    events.extend(t.translate(&json!({"type":"agent_settled"}), "turn"));

    let streamed: String = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, "hello [redacted] and sk");

    let cmd_streamed: String = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ContentDelta {
                stream_kind: ContentStreamKind::CommandOutput,
                text,
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cmd_streamed, "out [redacted] done");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EngineEvent::SubagentUpdate { .. })),
        "expected SubagentUpdate event: {events:?}"
    );

    let serialized = format!("{events:?}");
    assert!(!serialized.contains("sk-ext-secret-999"), "{serialized}");
    assert!(!serialized.contains("http-tok-88888"), "{serialized}");
    assert!(serialized.contains("[redacted]"), "{serialized}");
}

#[test]
fn screen_confirm_projects_prompt_and_reason_without_leaking_payload() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    for detail in [
        "Tool: goat.goat_screen_run",
        "Tool: goat.goat_call (screen.run)",
    ] {
        let events = t.translate(
            &json!({
                "type": "extension_ui_request",
                "id": format!("req-{detail}"),
                "method": "confirm",
                "title": "Allow Screen tool?",
                "message": detail
            }),
            "turn-1",
        );
        let opened = events
            .iter()
            .find_map(|event| match event {
                EngineEvent::RequestOpened { summary, item, .. } => {
                    Some((summary.as_str(), item.as_deref()))
                }
                _ => None,
            })
            .expect("RequestOpened for screen confirm");
        assert_eq!(opened.0, "Screen tool");
        let item = opened.1.expect("approval item");
        match &item.body {
            TurnItemBody::ApprovalRequest {
                prompt,
                reason,
                request_kind,
                ..
            } => {
                assert_eq!(*request_kind, ProviderRequestKind::Command);
                assert_eq!(prompt.as_deref(), Some("Screen tool"));
                assert_eq!(reason.as_deref(), Some(detail));
            }
            other => panic!("expected ApprovalRequest, got {other:?}"),
        }
        let serialized = format!("{events:?}");
        assert!(!serialized.contains("code"));
        assert!(!serialized.contains("invocationToken"));
    }
}

#[test]
fn pi_edit_diff_and_write_content_emit_live_inline_diffs() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    // 1. Pi edit returning details.diff (native Pi field)
    let _ = t.translate(
        &json!({
            "type": "tool_execution_start",
            "toolCallId": "call-edit",
            "toolName": "edit",
            "args": { "path": "src/lib.rs" }
        }),
        "turn-1",
    );
    let edit_events = t.translate(
        &json!({
            "type": "tool_execution_end",
            "toolCallId": "call-edit",
            "toolName": "edit",
            "isError": false,
            "result": {
                "content": [{ "type": "text", "text": "Updated src/lib.rs" }],
                "details": { "diff": "@@ -1 +1 @@\n-old\n+new\n" }
            }
        }),
        "turn-1",
    );
    let edit_item = edit_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item),
            _ => None,
        })
        .expect("edit ItemCompleted");
    assert!(
        matches!(
            &edit_item.body,
            TurnItemBody::FileChange {
                diff_str: Some(d),
                ..
            } if d == "@@ -1 +1 @@\n-old\n+new\n"
        ),
        "Pi edit details.diff must populate diff_str: {:?}",
        edit_item.body
    );

    // 2. Pi write creating a new file with args.content synthesizes a unified patch
    let _ = t.translate(
        &json!({
            "type": "tool_execution_start",
            "toolCallId": "call-write",
            "toolName": "write",
            "args": { "path": "notes/new.md", "content": "# Hello\nWorld\n" }
        }),
        "turn-1",
    );
    let write_events = t.translate(
        &json!({
            "type": "tool_execution_end",
            "toolCallId": "call-write",
            "toolName": "write",
            "isError": false,
            "result": {
                "content": [{ "type": "text", "text": "Wrote notes/new.md" }],
                "details": {}
            }
        }),
        "turn-1",
    );
    let write_item = write_events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item),
            _ => None,
        })
        .expect("write ItemCompleted");
    assert!(
        matches!(
            &write_item.body,
            TurnItemBody::FileChange {
                additions: Some(2),
                deletions: Some(0),
                patch: Some(p),
                patch_omitted: None,
                ..
            } if p.contains("diff --git a/notes/new.md b/notes/new.md")
                && p.contains("+# Hello\n+World")
        ),
        "Pi write must synthesize unified patch: {:?}",
        write_item.body
    );
}

#[test]
fn pi_subagent_projects_model_and_duration_ms() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    let events = t.translate(
        &json!({
            "type": "tool_execution_end",
            "toolCallId": "tc-sub-1",
            "toolName": "subagent",
            "isError": false,
            "result": {
                "details": {
                    "results": [
                        {
                            "agent": "scout",
                            "task": "Inspect files",
                            "model": "gpt-5.4-mini",
                            "durationMs": 12345,
                            "exitCode": 0,
                            "messages": [
                                { "role": "assistant", "content": [{ "type": "text", "text": "All clear." }] }
                            ]
                        }
                    ]
                }
            }
        }),
        "turn-1",
    );
    let sub = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::Subagent {
                    model,
                    duration_ms,
                    result,
                    ..
                } => Some((model.clone(), *duration_ms, result.clone())),
                _ => None,
            },
            _ => None,
        })
        .expect("subagent ItemCompleted");
    assert_eq!(sub.0.as_deref(), Some("gpt-5.4-mini"));
    assert_eq!(sub.1, Some(12_345));
    assert_eq!(sub.2.as_deref(), Some("All clear."));
}

#[test]
fn pi_usage_limit_auto_retry_emits_usage_limited_event() {
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into());
    let events = t.translate(
        &json!({
            "type": "auto_retry_start",
            "attempt": 1,
            "maxAttempts": 5,
            "delayMs": 3000,
            "errorMessage": "429 Too Many Requests: usage limit exceeded"
        }),
        "turn-ul",
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            EngineEvent::UsageLimited {
                turn_id: Some(turn),
                message,
                ..
            } if turn == "turn-ul" && message == "Pi usage limit reached."
        )),
        "expected UsageLimited from Pi auto_retry_start: {events:?}"
    );
}

/// A session without a secret of its own still hides what the shared rules know and the instance's
/// private home. A key split over two deltas can pass while it streams, as with Muse and OpenCode:
/// the finished item, which is what is stored, never holds it.
#[test]
fn a_session_without_secrets_is_still_redacted() {
    let home = std::env::temp_dir().join("goat2-pi-private-home");
    let key = "ghp_1234567890abcdefghij1234567890abcdef";
    let mut t = Translator::new(ThreadId::from("test"), "session".into(), "pi", "pi".into())
        .with_redaction(EngineRedaction::from_server_password(None, Some(&home)));
    let home = home.to_string_lossy().into_owned();
    let (first, second) = key.split_at(9);
    let whole = format!("use {key} in {home}/auth.json");
    let mut events = Vec::new();
    for (kind, field, text) in [
        ("text_delta", "delta", format!("use {first}")),
        (
            "text_delta",
            "delta",
            format!("{second} in {home}/auth.json"),
        ),
        ("text_end", "content", whole),
    ] {
        let mut update = json!({"type":kind,"contentIndex":0});
        update[field] = json!(text);
        events.extend(t.translate(
            &json!({"type":"message_update","assistantMessageEvent":update}),
            "turn",
        ));
    }
    events.extend(t.translate(
        &json!({"type":"tool_execution_start","toolCallId":"b","toolName":"bash","args":{"command":format!("curl -H {key} {home}/x")}}),
        "turn",
    ));
    events.extend(t.translate(
        &json!({"type":"tool_execution_end","toolCallId":"b","isError":false,"result":{"content":[{"type":"text","text":format!("{key} {home}")}]}}),
        "turn",
    ));
    let settled = |event: &&EngineEvent| !matches!(event, EngineEvent::TextDelta { .. });
    let shown = format!("{:?}", events.iter().filter(settled).collect::<Vec<_>>());
    assert!(shown.contains("curl -H"), "{shown}");
    assert!(!shown.contains(key), "{shown}");
    assert!(!format!("{events:?}").contains(&home), "{events:?}");
    assert!(shown.contains("<instance home>"), "{shown}");

    // Nothing at all to match exactly: the shared rules still run, on a live delta too.
    let bare = run(&[
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":format!("use {key}")}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":format!("use {key}")}}),
    ]);
    let bare = format!("{bare:?}");
    assert!(
        bare.contains("use [REDACTED]") && !bare.contains(key),
        "{bare}"
    );
}
