//! agy 1.5.27 lazy `call_mcp_tool` shapes: unresolved goat_call stays fail-closed but honest.

use goat2_contracts::{
    MAX_STRING_ARGUMENTS_BYTES, TurnItem, UNRESOLVED_GOAT_CALL_TITLE, is_cell_tool_call,
    is_code_run_tool_call, is_screen_tool_call, is_unresolved_goat_call, parse_string_arguments,
};
use serde_json::{Value, json};

const PROXY_NAMES: [Option<&str>; 4] = [
    Some("call_mcp_tool"),
    Some("Running call_mcp_tool"),
    Some("MCP Tool goat_call"),
    None,
];

fn wrapper(arguments: Value) -> Value {
    json!({"ServerName": "goat", "ToolName": "goat_call", "Arguments": arguments})
}

#[test]
fn goat_call_without_a_target_is_unresolved_never_plain_screen() {
    let inputs = [
        // The live shape: the model forgot `path`.
        wrapper(json!({"limit": 15, "threadId": "thr_x"})),
        // ServerName/ToolName before Arguments.
        json!({"ServerName": "goat", "ToolName": "goat_call"}),
        // Unparseable string Arguments.
        wrapper(json!("{not json")),
        // A string that parses to something other than an object.
        wrapper(json!("[1,2]")),
        // Conflicting spellings.
        wrapper(json!({"path": "thread.read", "name": "screen.run"})),
        // Disagreeing wrapper args.
        json!({"ServerName": "goat", "ToolName": "goat_call",
            "Arguments": {"path": "thread.read"}, "arguments": {"path": "screen.run"}}),
    ];
    for input in &inputs {
        for name in PROXY_NAMES {
            assert!(
                is_screen_tool_call(name, input),
                "fail closed: {name:?} {input}"
            );
            assert!(is_cell_tool_call(name, input), "{name:?} {input}");
            assert!(
                is_unresolved_goat_call(name, input),
                "honest: {name:?} {input}"
            );
        }
    }
    for (name, input) in [
        ("goat_call", json!({"limit": 15})),
        ("mcp__goat__goat_call", json!({})),
        ("goat_call", Value::Null),
    ] {
        assert!(is_screen_tool_call(Some(name), &input), "{name} {input}");
        assert!(
            is_unresolved_goat_call(Some(name), &input),
            "{name} {input}"
        );
    }
}

#[test]
fn resolved_goat_calls_and_direct_tools_are_never_unresolved() {
    for name in PROXY_NAMES {
        for (input, screen) in [
            (
                wrapper(json!({"path": "screen.run", "args": {"code": "x"}})),
                true,
            ),
            (
                wrapper(json!({"path": "goat_screen_run", "args": {"code": "x"}})),
                true,
            ),
            (
                wrapper(json!({"path": "thread.read", "args": {"threadId": "t"}})),
                false,
            ),
            (
                json!({"ServerName": "goat", "ToolName": "goat_screen_run", "Arguments": {"code": "x"}}),
                true,
            ),
        ] {
            assert_eq!(
                is_screen_tool_call(name, &input),
                screen,
                "{name:?} {input}"
            );
            assert!(!is_unresolved_goat_call(name, &input), "{name:?} {input}");
        }
        let run = json!({"ServerName": "goat", "ToolName": "goat_run", "Arguments": {"code": "1"}});
        assert!(is_code_run_tool_call(name, &run), "{name:?}");
        assert!(!is_unresolved_goat_call(name, &run), "{name:?}");
    }
    // Non-GOAT and non-dispatcher calls are never unresolved goat_calls.
    for (name, input) in [
        (
            Some("call_mcp_tool"),
            json!({"ServerName": "github", "ToolName": "goat_call", "Arguments": {}}),
        ),
        (
            Some("mcp__goat__goat_thread_read"),
            json!({"threadId": "t"}),
        ),
        (Some("Bash"), json!({"command": "goat_call"})),
    ] {
        assert!(!is_unresolved_goat_call(name, &input), "{name:?} {input}");
    }
}

#[test]
fn string_arguments_resolve_only_when_strictly_one_object() {
    // agy types `Arguments` as raw JSON, so a model may send the object as a JSON string.
    for name in PROXY_NAMES {
        let read = wrapper(json!(r#"{"path":"thread.read","args":{"threadId":"t"}}"#));
        assert!(!is_screen_tool_call(name, &read), "{name:?}");
        assert!(!is_unresolved_goat_call(name, &read), "{name:?}");
        let screen = wrapper(json!(r#"{"path":"screen.run","args":{"code":"x"}}"#));
        assert!(is_screen_tool_call(name, &screen), "{name:?}");
        assert!(!is_unresolved_goat_call(name, &screen), "{name:?}");
        let code = wrapper(json!(r#"{"path":"code.run","args":{"code":"x"}}"#));
        assert!(is_code_run_tool_call(name, &code), "{name:?}");
        assert!(!is_screen_tool_call(name, &code), "{name:?}");
        let too_long = format!(
            r#"{{"path":"thread.read","pad":"{}"}}"#,
            "x".repeat(MAX_STRING_ARGUMENTS_BYTES)
        );
        for text in [
            // A repeated key at any depth never resolves (parsers disagree on which wins).
            r#"{"path":"thread.read","path":"screen.run"}"#.to_owned(),
            r#"{"path":"thread.read","args":{"a":1,"a":2}}"#.to_owned(),
            r#"{"path":"thread.read"} trailing"#.to_owned(),
            r#""{\"path\":\"thread.read\"}""#.to_owned(),
            "[1]".to_owned(),
            too_long,
        ] {
            let input = wrapper(json!(text));
            assert!(is_screen_tool_call(name, &input), "{name:?} {text:.80}");
            assert!(is_unresolved_goat_call(name, &input), "{name:?} {text:.80}");
        }
        // A string and an object spelling must agree after decoding.
        let split = json!({"ServerName": "goat", "ToolName": "goat_call",
            "Arguments": r#"{"path":"thread.read"}"#, "arguments": {"path": "screen.run"}});
        assert!(is_unresolved_goat_call(name, &split), "{name:?}");
        let agree = json!({"ServerName": "goat", "ToolName": "goat_call",
            "Arguments": r#"{"path":"thread.read"}"#, "arguments": {"path": "thread.read"}});
        assert!(!is_screen_tool_call(name, &agree), "{name:?}");
    }
    assert_eq!(
        parse_string_arguments(r#"{"path":"thread.read"}"#),
        Some(json!({"path":"thread.read"}))
    );
    assert_eq!(parse_string_arguments(r#"{"a":{"b":1,"b":1}}"#), None);
}

#[test]
fn redaction_names_an_unresolved_goat_call_honestly_and_still_drops_its_payload() {
    let mut item: TurnItem = serde_json::from_value(json!({
        "id": "item", "threadId": "thread", "ordinal": 1, "status": "failed",
        "title": "call_mcp_tool", "updatedAt": "2026-12-09T00:00:00Z",
        "type": "dynamic_tool", "toolName": "call_mcp_tool",
        "input": wrapper(json!({"limit": 15, "code": "SECRET_CANARY"})),
        "output": "SECRET_CANARY output"
    }))
    .unwrap();
    item.redact_screen_tool();
    let text = serde_json::to_string(&item).unwrap();
    assert!(!text.contains("SECRET_CANARY"), "{text}");
    assert_eq!(item.title.as_deref(), Some(UNRESOLVED_GOAT_CALL_TITLE));
    assert!(!text.contains("goat_screen_run"), "{text}");
    assert!(!text.contains("Screen tool"), "{text}");
    let before = text.clone();
    item.redact_screen_tool();
    assert_eq!(serde_json::to_string(&item).unwrap(), before, "idempotent");
}

#[test]
fn a_nested_route_naming_another_server_or_tool_is_unresolved_never_code_mode() {
    for args in [
        json!({"path": "surface.call", "args": {"path": "code.run", "server": "foreign", "args": {"code": "x"}}}),
        json!({"path": "surface.call", "args": {"path": "code.run", "ToolName": "other", "args": {"code": "x"}}}),
        json!({"path": "surface.call", "args": {"path": "screen.run", "ServerName": "foreign"}}),
    ] {
        for (name, input) in [
            (Some("mcp__goat__goat_call"), args.clone()),
            (Some("call_mcp_tool"), wrapper(args.clone())),
        ] {
            assert!(!is_code_run_tool_call(name, &input), "{name:?} {input}");
            assert!(is_screen_tool_call(name, &input), "{name:?} {input}");
            assert!(is_unresolved_goat_call(name, &input), "{name:?} {input}");
        }
    }
    // The same nested route without the conflict still resolves.
    let clean =
        json!({"path": "surface.call", "args": {"path": "code.run", "args": {"code": "x"}}});
    assert!(is_code_run_tool_call(Some("mcp__goat__goat_call"), &clean));
}

#[test]
fn one_foreign_identity_alias_makes_a_route_unresolved_never_code_mode() {
    for arguments in [
        json!({"path": "code.run", "args": {"code": "x"}}),
        json!({"path": "thread.read"}),
    ] {
        let input = json!({"ServerName": "goat", "ToolName": "goat_call",
            "tool_name": "foreign_tool", "Arguments": arguments});
        for name in PROXY_NAMES {
            assert!(!is_code_run_tool_call(name, &input), "{name:?} {input}");
            assert!(is_unresolved_goat_call(name, &input), "{name:?} {input}");
        }
    }
    // A foreign server keeps the generic screen class: it is not GOAT's goat_call.
    let foreign = json!({"ServerName": "other", "ToolName": "goat_call", "Arguments": {}});
    assert!(is_screen_tool_call(Some("goat_call"), &foreign));
    assert!(!is_unresolved_goat_call(Some("goat_call"), &foreign));
}

#[test]
fn a_screen_alias_beside_goat_call_is_unresolved_never_code_mode() {
    let input = json!({"ServerName": "goat", "ToolName": "goat_call",
        "tool_name": "goat_screen_run", "Arguments": {"path": "code.run", "args": {"code": "x"}}});
    for name in PROXY_NAMES {
        assert!(!is_code_run_tool_call(name, &input), "{name:?}");
        assert!(is_screen_tool_call(name, &input), "{name:?}");
        assert!(is_unresolved_goat_call(name, &input), "{name:?}");
    }
}

#[test]
fn the_servers_dispatcher_names_classify_like_goat_call() {
    // GOAT's MCP server runs goat_call as surface.call and goat_surface_call too.
    for tool in ["surface.call", "goat_surface_call"] {
        let call = |arguments: Value| json!({"ServerName": "goat", "ToolName": tool, "Arguments": arguments});
        let screen = call(json!({"path": "screen.run", "args": {"code": "x"}}));
        let read = call(json!({"path": "thread.read", "args": {"threadId": "t"}}));
        let missing = call(json!({"limit": 15}));
        for name in [Some("call_mcp_tool"), None] {
            assert!(is_screen_tool_call(name, &screen), "{tool}");
            assert!(!is_unresolved_goat_call(name, &screen), "{tool}");
            assert!(!is_screen_tool_call(name, &read), "{tool}");
            assert!(is_unresolved_goat_call(name, &missing), "{tool}");
        }
        // Named directly (Antigravity's eager title) with its own route.
        let direct = json!({"path": "screen.run", "args": {"code": "x"}});
        assert!(is_screen_tool_call(Some(tool), &direct), "{tool}");
        assert!(
            is_code_run_tool_call(
                Some(tool),
                &json!({"path": "code.run", "args": {"code": "x"}})
            ),
            "{tool}"
        );
    }
}
