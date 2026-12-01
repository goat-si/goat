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
        ("cellWallMs", 30000),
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
            json!({"code": "return 1", "lineageId": "lin_ABC-09", "limits": {"callsPerCell": 64, "pendingCalls": 8}}),
            true,
        ),
        (json!({"code": "return 1", "lineageId": ""}), false),
        (json!({"code": "return 1", "lineageId": "bad space"}), false),
        (
            json!({"code": "return 1", "lineageId": "a".repeat(129)}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"callsPerCell": 65}}),
            false,
        ),
        (
            json!({"code": "return 1", "limits": {"pendingCalls": 9}}),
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

    let bad_limits = CodeRunLimitsInput {
        calls_per_cell: Some(65),
        ..CodeRunLimitsInput::default()
    };
    assert!(serde_json::to_value(bad_limits).is_err());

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
        assert!(is_screen_tool_call(Some(name), &input), "{name}: {input}");
    }
}
