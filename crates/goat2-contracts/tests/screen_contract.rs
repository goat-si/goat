use goat2_contracts::{ScreenRunLimitsInput, ScreenRunRequest, ScreenRunResult, TurnItem, codegen};
use serde_json::{Value, json};

#[test]
fn result_truncation_is_optional_open_and_schema_matches() {
    let validator = jsonschema::validator_for(&codegen::schema_value::<ScreenRunResult>()).unwrap();
    let base = json!({"runId":"r", "turnId":"t", "cellId":"c", "status":"completed", "console":[], "availability":[]});
    for (field, valid) in [
        (None, true),
        (
            Some(json!([
                "value",
                "console",
                "context_reset",
                "future_reason"
            ])),
            true,
        ),
        (Some(json!([])), true),
        (Some(Value::Null), false),
        (Some(json!([1])), false),
    ] {
        let mut value = base.clone();
        if let Some(field) = field {
            value["truncated"] = field;
        }
        let decoded = serde_json::from_value::<ScreenRunResult>(value.clone());
        assert_eq!(decoded.is_ok(), valid, "serde: {value}");
        assert_eq!(validator.is_valid(&value), valid, "schema: {value}");
        if let Ok(result) = decoded {
            let serialized = serde_json::to_value(result).unwrap();
            if value.get("truncated").is_some() {
                assert_eq!(serialized["truncated"], value["truncated"]);
            } else {
                assert!(serialized.get("truncated").is_none());
            }
        }
    }
}

fn parity(value: Value, expected: bool) {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let decoded = serde_json::from_value::<ScreenRunRequest>(value.clone()).is_ok();
    assert_eq!(decoded, expected, "serde: {value}");
    let source = value.get("code").and_then(Value::as_str).unwrap_or("");
    assert_eq!(
        validator.is_valid(&value),
        expected,
        "schema disagrees with serde for source of {} bytes and {} Unicode characters",
        source.len(),
        source.chars().count(),
    );
}

#[test]
fn fixtures_and_closed_fields() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/screen_run_request/example.json")).unwrap();
    parity(fixture, true);
    parity(json!({"code":"return 1"}), true);
    for value in [
        json!({}),
        json!({"code":""}),
        json!({"code":"x","clientRequestId":"id"}),
        json!({"code":"x","source":"x"}),
        json!({"code":"x","limits":{"extra":1}}),
        json!({"code":"x","reset":null}),
        json!({"code":"x","title":null}),
        json!({"code":"x","limits":null}),
        json!({"code":"x","invocationToken":null}),
    ] {
        parity(value, false);
    }
}

#[test]
fn source_boundaries_agree_where_schema_can_express_them() {
    for (source, ok) in [
        ("a".repeat(65536), true),
        ("a".repeat(65537), false),
        ("é".repeat(32768), true),
        ("😀".repeat(16384), true),
        ("a".repeat(65532) + "😀", true),
    ] {
        parity(json!({"code":source}), ok);
    }
    let source = "\u{0000}".repeat(65536);
    assert!(serde_json::to_vec(&json!({"code":source})).unwrap().len() > 393_000);
}

#[test]
fn source_schema_counts_characters_but_serde_enforces_utf8_bytes() {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for source in [
        "é".repeat(32768) + "a",
        "😀".repeat(16384) + "a",
        "a".repeat(65533) + "😀",
    ] {
        assert_eq!(source.len(), 65537);
        let value = json!({"code":source});
        assert!(
            validator.is_valid(&value),
            "schema counts Unicode characters"
        );
        assert!(
            serde_json::from_value::<ScreenRunRequest>(value).is_err(),
            "serde enforces UTF-8 bytes"
        );
    }
}

#[test]
fn title_and_token_boundaries_match_schema_and_debug_redacts() {
    let schema = codegen::schema_value::<ScreenRunRequest>();
    let title_schema = &schema["properties"]["title"];
    for pattern in [&title_schema["pattern"], &title_schema["not"]["pattern"]] {
        assert!(
            !pattern.as_str().unwrap().contains("\\u"),
            "the advertised title patterns must also work with Go RE2"
        );
    }
    for (title, ok) in [
        ("".into(), false),
        (" \t\u{a0}\u{feff}".into(), false),
        ("\u{1680}\u{2007}\u{202f}\u{205f}\u{3000}".into(), false),
        (" a ".into(), true),
        ("a".repeat(80), true),
        ("a".repeat(81), false),
        ("😀".repeat(80), true),
        ("line\nline".into(), false),
        ("line\n".into(), false),
        ("line\rline".into(), false),
        ("line\u{b}line".into(), false),
        ("line\u{c}line".into(), false),
        ("line\u{85}line".into(), false),
        ("line\u{2028}line".into(), false),
        ("line\u{2029}line".into(), false),
    ] {
        parity(json!({"code":"x", "title":title}), ok);
    }
    let token = format!("scrnv1_{}", "A".repeat(43));
    for (candidate, ok) in [
        (token.clone(), true),
        (format!("scrnv1_{}", "A".repeat(42)), false),
        (format!("scrnv1_{}B", "A".repeat(42)), false),
        (format!("scrnv2_{}", "A".repeat(43)), false),
        (format!("scrnv1_{}!", "A".repeat(42)), false),
    ] {
        parity(json!({"code":"x", "invocationToken":candidate}), ok);
    }
    let request: ScreenRunRequest = serde_json::from_value(
        json!({"code":"CODE_CANARY", "title":"TITLE_CANARY", "invocationToken":token}),
    )
    .unwrap();
    let debug = format!("{request:?}");
    for canary in [token.as_str(), "CODE_CANARY", "TITLE_CANARY"] {
        assert!(!debug.contains(canary));
    }
}

#[test]
fn every_limit_has_matching_positive_lowering_only_bounds() {
    let fields = [
        ("sourceBytes", 65536),
        ("argBytes", 65536),
        ("returnBytes", 65536),
        ("consoleBytes", 16384),
        ("heapBytes", 16777216),
        ("stackBytes", 1048576),
        ("cellWallMs", 120000),
        ("callsPerCell", 16),
        ("pendingCalls", 4),
        ("treeBytes", 131072),
        ("imageBytes", 2097152),
        ("journalEntries", 64),
        ("activeChildren", 4),
    ];
    for (field, max) in fields {
        for (value, ok) in [
            (json!(1), true),
            (json!(1.0), true),
            (json!(max), true),
            (json!(0), false),
            (json!(-1), false),
            (json!(max + 1), false),
            (json!(1.5), false),
            (Value::Null, false),
        ] {
            let request = json!({"code":"x", "limits":{field:value}});
            parity(request, ok);
        }
    }
    let limits = ScreenRunLimitsInput {
        calls_per_cell: Some(17),
        ..ScreenRunLimitsInput::default()
    };
    assert!(serde_json::to_value(limits).is_err());
}

#[test]
fn screen_tool_redaction_covers_provider_names_and_nested_dispatch() {
    fn item(name: Option<&str>, input: Value) -> TurnItem {
        serde_json::from_value(json!({
            "id":"item", "threadId":"thread", "runId":null,
            "providerThreadId":null, "providerTurnId":null, "nativeItemRef":null,
            "parentItemId":null, "ordinal":1, "status":"running", "title":"TITLE_CANARY",
            "startedAt":null, "completedAt":null, "updatedAt":"2026-11-30T00:00:00Z",
            "type":"dynamic_tool", "toolName":name, "input":input,
            "output":"OUTPUT_CANARY", "toolSummary":"SUMMARY_CANARY",
            "outputMeta":{"futureField":"META_CANARY"}
        }))
        .unwrap()
    }
    let cases = [
        ("goat_screen_run", json!({"code":"SOURCE_CANARY"})),
        (
            "mcp__goat__goat_screen_run",
            json!({"code":"SOURCE_CANARY"}),
        ),
        (
            "Run mcp_goat_goat_screen_run?",
            json!({"code":"SOURCE_CANARY"}),
        ),
        (
            "mcp__goat__goat_call",
            json!({"path":"screen.run", "args":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "goat_call",
            json!({"path":"goat_screen_run", "args":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "goat_call",
            json!({"path":"surface.call", "args":{"path":"screen.run", "args":{"code":"SOURCE_CANARY"}}}),
        ),
        (
            "goat_call",
            json!("{\"path\":\"screen.run\",\"args\":{\"code\":\"SOURCE_CANARY\"}}"),
        ),
        (
            "MCP Tool goat_call",
            json!({"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"screen.run", "args":{"code":"SOURCE_CANARY"}}}),
        ),
        (
            "MCP Tool",
            json!({"ServerName":"goat", "ToolName":"goat_screen_run", "Arguments":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "MCP Tool goat_call",
            json!({"ServerName":"goat", "ToolName":"goat_call"}),
        ),
        (
            "MCP Tool goat_call",
            json!({"ServerName":"other", "ToolName":"goat_call", "Arguments":{"path":"screen.run"}}),
        ),
        ("goat_call", json!("{incomplete SOURCE_CANARY")),
        (
            "use_tool",
            json!({"tool_name":"goat__goat_call", "tool_input":{"path":"screen.run", "args":{"code":"SOURCE_CANARY"}}}),
        ),
        ("use_tool", json!({"tool_input":{"code":"SOURCE_CANARY"}})),
        (
            "call_mcp_tool",
            json!({"ServerName":"goat", "Arguments":{"code":"SOURCE_CANARY"}}),
        ),
    ];
    for (name, input) in cases {
        let mut item = item(Some(name), input);
        item.redact_screen_tool();
        let redacted = serde_json::to_string(&item).unwrap();
        for canary in [
            "SOURCE_CANARY",
            "TITLE_CANARY",
            "OUTPUT_CANARY",
            "SUMMARY_CANARY",
            "META_CANARY",
        ] {
            assert!(!redacted.contains(canary), "{name}");
        }
        let once = item.clone();
        item.redact_screen_tool();
        assert_eq!(item, once, "redaction is idempotent");
    }
    for (name, input) in [
        ("other_tool", json!({"code":"SOURCE_CANARY"})),
        (
            "mcp__goat__goat_call",
            json!({"path":"thread.read", "args":{"code":"SOURCE_CANARY"}}),
        ),
        (
            "MCP Tool",
            json!({"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"thread.read"}}),
        ),
        (
            "use_tool",
            json!({"tool_name":"other__read", "tool_input":{"code":"SOURCE_CANARY"}}),
        ),
    ] {
        let mut item = item(Some(name), input);
        let original = item.clone();
        item.redact_screen_tool();
        assert_eq!(item, original, "non-screen items remain unchanged");
    }
    for name in [None, Some("use_tool")] {
        for input in [
            json!({"server":"other", "tool":"goat_screen_run", "arguments":{"code":"SOURCE_CANARY"}}),
            json!({"server":"goat", "tool":"goat_screen_run", "arguments":{"code":"SOURCE_CANARY"}}),
            json!({"server":"goat", "tool":"goat_call", "arguments":{"path":"surface.call", "args":{"path":"screen.run", "args":{"code":"SOURCE_CANARY"}}}}),
        ] {
            let mut item = item(name, input);
            item.redact_screen_tool();
            assert!(!serde_json::to_string(&item).unwrap().contains("CANARY"));
        }
        for input in [
            json!({"server":"goat", "tool":"other", "arguments":{"path":"screen.run", "code":"SOURCE_CANARY"}}),
            json!({"server":"goat", "tool":"goat_call", "arguments":{"path":"thread.read", "args":{"code":"SOURCE_CANARY"}}}),
        ] {
            let mut item = item(name, input);
            let original = item.clone();
            item.redact_screen_tool();
            assert_eq!(item, original);
        }
    }
}

/// A dispatcher call naming its target through any v1 spelling keeps its ordinary projection; a
/// screen target in any spelling, or no resolvable target, is redacted.
#[test]
fn dispatcher_targets_in_every_v1_spelling_are_classified() {
    use goat2_contracts::is_screen_tool_call;
    use serde_json::json;

    let call = Some("mcp__goat__goat_call");
    for ordinary in [
        json!({"path": "thread.send"}),
        json!({"name": "thread.send"}),
        json!({"tool": "thread.send"}),
        json!({"resource": "thread", "verb": "send", "input": {"message": "x"}}),
        json!({"path": "surface.call", "args": {"resource": "html", "verb": "render"}}),
        json!({"path": "surface.call", "arguments": {"path": "html.render"}}),
    ] {
        assert!(!is_screen_tool_call(call, &ordinary), "{ordinary}");
    }
    for screen in [
        json!({"path": "screen.run"}),
        json!({"resource": "screen", "verb": "run"}),
        json!({"path": "html.render", "tool": "screen.run"}),
        json!({"path": "surface.call", "input": {"name": "goat_screen_run"}}),
        json!({"path": "surface.call"}),
        json!({"args": {"code": "1"}}),
        json!("not json"),
    ] {
        assert!(is_screen_tool_call(call, &screen), "{screen}");
    }
}

#[test]
fn dispatcher_depth_limit_matches_target_resolution() {
    for depth in [8, 9] {
        let mut input = json!({"path":"html.render"});
        for _ in 0..depth {
            input = json!({"path":"surface.call", "args":input});
        }
        let target = goat2_contracts::goat_call_target(&input);
        assert_eq!(
            target,
            if depth == 8 {
                json!({"path":"html.render"})
            } else {
                Value::Null
            }
        );
        assert_eq!(
            goat2_contracts::is_screen_tool_call(Some("goat_call"), &input),
            depth == 9
        );
    }
}

#[test]
fn conflicting_dispatcher_argument_spellings_fail_closed() {
    let html = json!({"path":"surface.call", "args":{"path":"html.render"}});
    let screen = json!({"path":"screen.run"});
    for input in [
        json!({"path":"surface.call", "arguments":html, "input":screen}),
        json!({"path":"surface.call", "arguments":html, "args":screen}),
        json!({"path":"surface.call", "args":html, "input":screen}),
        json!({"path":"surface.call", "args":{"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}}),
        json!({"path":"surface.call", "tool":"goat_call", "args":{"path":"html.render"}}),
    ] {
        assert_eq!(
            goat2_contracts::goat_call_target(&input),
            Value::Null,
            "{input}"
        );
        assert!(
            goat2_contracts::is_screen_tool_call(Some("goat_call"), &input),
            "{input}"
        );
    }
    let consistent = json!({"path":"surface.call", "arguments":html, "args":html, "input":html});
    assert_eq!(
        goat2_contracts::goat_call_target(&consistent),
        json!({"path":"html.render"})
    );
    assert!(!goat2_contracts::is_screen_tool_call(
        Some("goat_call"),
        &consistent
    ));
    assert!(goat2_contracts::is_screen_tool_call(
        Some("call_mcp_tool"),
        &json!({"server":"goat", "tool":"goat_call", "arguments":{"path":"html.render"}, "input":{"path":"screen.run"}})
    ));
}

#[test]
fn dispatcher_requires_consistent_identity_and_valid_target() {
    use goat2_contracts::is_screen_tool_call as screen;
    use serde_json::json;
    for name in ["goat_call", "mcp__goat__goat_call"] {
        for input in [
            json!({"path":"html.render", "tool_name":"goat__goat_screen_run"}),
            json!({"path":123, "name":"html.render"}),
            json!({"path":"html.render", "resource": 123, "verb":"render"}),
            json!({"path":"html.render", "tool_name":"other__read"}),
            json!({"path":"surface.call", "args":{"path":false,"name":"html.render"}}),
        ] {
            assert!(screen(Some(name), &input), "{name}: {input}");
        }
    }
    for identity in [
        json!({}),
        json!({"tool_name":"goat__goat_call"}),
        json!({"server":"goat", "tool":"goat_call"}),
    ] {
        let mut wrapper = identity;
        wrapper["arguments"] = json!({"path":"surface.call", "args":{"path":"html.render"}});
        if wrapper.get("server").is_some() {
            assert!(!screen(Some("use_tool"), &wrapper), "{wrapper}");
        }
    }
}

#[test]
fn dispatcher_identity_and_target_matrix() {
    use goat2_contracts::is_screen_tool_call;
    use serde_json::json;
    for own in ["goat_call", "mcp__goat__goat_call"] {
        for (identity, valid_identity) in [
            (json!({}), true),
            (json!({"tool_name":"goat__goat_call"}), true),
            (json!({"tool_name":"goat__goat_screen_run"}), false),
            (json!({"tool_name":"other__read"}), false),
            (json!({"tool_name":42}), false),
            (json!({"ServerName":"other", "ToolName":"goat_call"}), false),
            (json!({"ServerName":"goat", "ToolName":false}), false),
        ] {
            for (target, valid_target) in [
                (json!({"path":"html.render"}), true),
                (json!({"path":"screen.run"}), false),
                (json!({"path":123,"name":"html.render"}), false),
                (json!({"path":"html.render","resource":null}), false),
                (
                    json!({"path":"surface.call","args":{"path":"html.render"}}),
                    true,
                ),
                (
                    json!({"path":"surface.call","args":{"path":"html.render","tool_name":"other__read"}}),
                    false,
                ),
            ] {
                let mut input = target.clone();
                input
                    .as_object_mut()
                    .unwrap()
                    .extend(identity.as_object().unwrap().clone());
                assert_eq!(
                    is_screen_tool_call(Some(own), &input),
                    !(valid_identity && valid_target),
                    "{own}: {input}"
                );
            }
        }
    }
    for own in ["use_tool", "call_mcp_tool", "MCP Tool"] {
        for (server, tool, identity_ok) in [
            (json!("goat"), json!("goat_call"), true),
            (json!("other"), json!("goat_call"), false),
            (json!(3), json!("goat_call"), false),
            (json!("goat"), json!("goat_screen_run"), false),
        ] {
            for (route, route_ok) in [
                (json!({"path":"html.render"}), true),
                (
                    json!({"path":"surface.call","args":{"path":"html.render"}}),
                    true,
                ),
                (json!({"path":"screen.run"}), false),
                (json!({"path":false,"name":"html.render"}), false),
            ] {
                let input = json!({"server":server, "tool":tool, "arguments":route});
                assert_eq!(
                    is_screen_tool_call(Some(own), &input),
                    !(identity_ok && route_ok),
                    "{own}: {input}"
                );
            }
        }
    }
}

#[test]
fn code_run_request_and_goat_run_redaction_contracts() {
    use goat2_contracts::{CodeRunLimitsInput, CodeRunRequest, is_screen_tool_call};

    let schema = codegen::schema_value::<CodeRunRequest>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (value, valid) in [
        (json!({"code": "return 1"}), true),
        (
            json!({
                "code": "return 1",
                "lineageId": "lin_ABC-09",
                "limits": {
                    "callsPerCell": 128,
                    "pendingCalls": 32,
                    "returnBytes": 524288,
                    "consoleBytes": 65536
                }
            }),
            true,
        ),
        (json!({"code": "return 1", "lineageId": ""}), false),
        (json!({"code": "return 1", "lineageId": "bad space"}), false),
        (
            json!({"code": "return 1", "lineageId": "a".repeat(129)}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"callsPerCell": 129}}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"pendingCalls": 33}}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"returnBytes": 524289}}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"consoleBytes": 65537}}),
            false,
        ),
        (json!({"code": "return 1", "reset": null}), false),
        (json!({"code": "return 1", "limits": null}), false),
    ] {
        assert_eq!(
            serde_json::from_value::<CodeRunRequest>(value.clone()).is_ok(),
            valid,
            "serde: {value}"
        );
        assert_eq!(validator.is_valid(&value), valid, "schema: {value}");
    }

    let req: CodeRunRequest = serde_json::from_value(json!({
        "code": "SECRET_CODE_CANARY",
        "title": "SECRET_TITLE_CANARY",
        "lineageId": "lin_1"
    }))
    .unwrap();
    let dbg = format!("{req:?}");
    assert!(!dbg.contains("SECRET_CODE_CANARY"));
    assert!(!dbg.contains("SECRET_TITLE_CANARY"));
    assert!(dbg.contains("lin_1"));

    for bad_limits in [
        CodeRunLimitsInput {
            calls_per_cell: Some(129),
            ..CodeRunLimitsInput::default()
        },
        CodeRunLimitsInput {
            pending_calls: Some(33),
            ..CodeRunLimitsInput::default()
        },
        CodeRunLimitsInput {
            return_bytes: Some(524289),
            ..CodeRunLimitsInput::default()
        },
        CodeRunLimitsInput {
            console_bytes: Some(65537),
            ..CodeRunLimitsInput::default()
        },
    ] {
        assert!(serde_json::to_value(bad_limits).is_err());
    }

    for (name, input) in [
        ("goat_run", json!({"code": "SECRET"})),
        ("goat__goat_run", json!({"code": "SECRET"})),
        ("mcp__goat__goat_run", json!({"code": "SECRET"})),
        ("mcp_goat_goat_run", json!({"code": "SECRET"})),
        (
            "goat_call",
            json!({"path": "code.run", "args": {"code": "SECRET"}}),
        ),
        (
            "mcp__goat__goat_call",
            json!({"path": "goat_run", "args": {"code": "SECRET"}}),
        ),
    ] {
        assert!(
            goat2_contracts::is_code_run_tool_call(Some(name), &input),
            "code_run match: {name}: {input}"
        );
        assert!(
            !is_screen_tool_call(Some(name), &input),
            "goat_run must NOT be misclassified as screen tool: {name}: {input}"
        );
        assert!(
            goat2_contracts::is_cell_tool_call(Some(name), &input),
            "cell_tool_call covers goat_run: {name}: {input}"
        );
    }

    // Conflicting identities (smuggling goat_screen_run beside goat_run) fail closed as screen tool.
    let smuggled = json!({
        "tool_name": "goat__goat_run",
        "ToolName": "goat_screen_run",
        "code": "SECRET"
    });
    assert!(!goat2_contracts::is_code_run_tool_call(
        Some("use_tool"),
        &smuggled
    ));
    assert!(is_screen_tool_call(Some("use_tool"), &smuggled));
}

#[test]
fn redact_screen_tool_preserves_goat_run_identity_and_screen_run_safe_metadata() {
    // 1. goat_run preserves toolName, title, toolSummary, outputMeta.innerCalls, and strips raw code.
    let mut code_item: TurnItem = serde_json::from_value(json!({
        "id": "item-code",
        "threadId": "thread-1",
        "runId": "run-1",
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": 1,
        "status": "completed",
        "title": "Inspect workspace",
        "startedAt": "2026-12-02T00:00:00Z",
        "completedAt": "2026-12-02T00:00:01Z",
        "updatedAt": "2026-12-02T00:00:01Z",
        "type": "dynamic_tool",
        "toolName": "goat_run",
        "input": {
            "code": "RAW_CODE_SOURCE_CANARY",
            "title": "Inspect workspace",
            "lineageId": "lin_123"
        },
        "output": {"status": "completed"},
        "toolSummary": "2 calls (project.list, worktree.status)",
        "outputMeta": {
            "innerCalls": [
                {"path": "project.list", "status": "completed", "durationMs": 12},
                {"path": "worktree.status", "status": "completed", "durationMs": 8, "parallel": true}
            ],
            "innerCallsTotal": 2
        }
    }))
    .unwrap();
    code_item.redact_screen_tool();
    let json_text = serde_json::to_string(&code_item).unwrap();
    assert!(!json_text.contains("RAW_CODE_SOURCE_CANARY"));
    assert_eq!(code_item.title.as_deref(), Some("Inspect workspace"));
    match &code_item.body {
        goat2_contracts::TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            ..
        } => {
            assert_eq!(tool_name.as_deref(), Some("goat_run"));
            assert_eq!(input["path"], "code.run");
            assert_eq!(input["title"], "Inspect workspace");
            assert_eq!(input["lineageId"], "lin_123");
            assert_eq!(
                tool_summary.as_deref(),
                Some("2 calls (project.list, worktree.status)")
            );
            assert_eq!(
                output_meta
                    .as_deref()
                    .and_then(|m| m.inner_calls.as_ref())
                    .map(Vec::len),
                Some(2)
            );
        }
        other => panic!("unexpected body: {other:?}"),
    }
    let once = code_item.clone();
    code_item.redact_screen_tool();
    assert_eq!(code_item, once, "goat_run redaction is idempotent");

    // 2. goat_screen_run strips code/output/untrusted fields while preserving safe title, targets, and steps.
    let mut screen_item: TurnItem = serde_json::from_value(json!({
        "id": "item-screen",
        "threadId": "thread-1",
        "runId": "run-1",
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": 2,
        "status": "completed",
        "title": "UNTRUSTED_PROVIDER_LABEL_CANARY",
        "startedAt": "2026-12-02T00:00:00Z",
        "completedAt": "2026-12-02T00:00:01Z",
        "updatedAt": "2026-12-02T00:00:01Z",
        "type": "dynamic_tool",
        "toolName": "mcp__goat__goat_screen_run",
        "input": {
            "code": "TYPED_SECRET_CANARY",
            "title": "Calculator: 123 + 456"
        },
        "output": {"value": "RAW_DOM_CANARY"},
        "toolSummary": "UNTRUSTED_SUMMARY_CANARY",
        "outputMeta": {
            "futureField": "UNTRUSTED_META_CANARY",
            "screenRun": {
                "cellId": "cell_9",
                "status": "completed",
                "action": "input",
                "actionCount": 3,
                "durationMs": 420,
                "steps": ["bindApp", "click", "observe"],
                "targets": [
                    {"kind": "app", "label": "Calculator", "bundleId": "com.apple.calculator"}
                ]
            }
        }
    }))
    .unwrap();
    screen_item.redact_screen_tool();
    let redacted = serde_json::to_string(&screen_item).unwrap();
    for canary in [
        "TYPED_SECRET_CANARY",
        "RAW_DOM_CANARY",
        "UNTRUSTED_PROVIDER_LABEL_CANARY",
        "UNTRUSTED_SUMMARY_CANARY",
        "UNTRUSTED_META_CANARY",
    ] {
        assert!(!redacted.contains(canary), "canary leaked: {canary}");
    }
    assert_eq!(screen_item.title.as_deref(), Some("Calculator: 123 + 456"));
    match &screen_item.body {
        goat2_contracts::TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            tool_summary,
            output_meta,
            ..
        } => {
            assert_eq!(tool_name.as_deref(), Some("goat_screen_run"));
            assert_eq!(*input, serde_json::Value::Null);
            assert!(output.is_none());
            assert_eq!(
                tool_summary.as_deref(),
                Some("Calculator: 123 + 456 · Calculator · 3 actions (bindApp, click, observe)")
            );
            let sr = output_meta
                .as_deref()
                .and_then(|m| m.screen_run.as_ref())
                .expect("screenRun preserved");
            assert_eq!(sr.title.as_deref(), Some("Calculator: 123 + 456"));
            assert_eq!(sr.targets.as_ref().unwrap()[0].label, "Calculator");
            assert_eq!(
                sr.targets.as_ref().unwrap()[0].bundle_id.as_deref(),
                Some("com.apple.calculator")
            );
        }
        other => panic!("unexpected body: {other:?}"),
    }
    let once = screen_item.clone();
    screen_item.redact_screen_tool();
    assert_eq!(screen_item, once, "goat_screen_run redaction is idempotent");
}
