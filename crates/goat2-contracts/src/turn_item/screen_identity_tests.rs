//! Turn item regression tests.

use super::*;
use serde_json::json;

#[test]
fn named_tools_and_conflicting_wrappers_fail_closed() {
    for (name, input) in [
        (
            "goat_call",
            json!({"path":"screen.run", "tool_name":"other__read"}),
        ),
        ("goat_screen_run", json!({"tool_name":"other__read"})),
        (
            "use_tool",
            json!({"tool_name":"goat__goat_call", "path":"screen.run"}),
        ),
        (
            "generic",
            json!({"tool_name":"other__read", "path":"screen.run"}),
        ),
    ] {
        assert!(is_screen_tool_call(Some(name), &input), "{name}: {input}");
    }
}

#[test]
fn code_run_matches_only_strict_goat_mcp_identities_and_rejects_shell_titles() {
    for (name, input) in [
        (Some("goat_run"), json!({"code": "return 1"})),
        (Some("goat__goat_run"), json!({"code": "return 1"})),
        (Some("mcp__goat__goat_run"), json!({"code": "return 1"})),
        (Some("mcp_goat_goat_run"), json!({"code": "return 1"})),
        (Some("goat_code_run"), json!({"code": "return 1"})),
        (
            Some("mcp__goat__goat_code_run"),
            json!({"code": "return 1"}),
        ),
        (Some("mcp_goat_goat_code_run"), json!({"code": "return 1"})),
        (Some("default_api:goat_run"), json!({"code": "return 1"})),
        (
            Some("default_api:mcp_goat_goat_run"),
            json!({"code": "return 1"}),
        ),
        (Some("Running goat_run"), json!({"code": "return 1"})),
        (
            Some("Running mcp_goat_goat_run"),
            json!({"code": "return 1"}),
        ),
        (Some("Run mcp_goat_goat_run?"), json!({"code": "return 1"})),
        (Some("MCP Tool: goat/goat_run"), json!({"code": "return 1"})),
        (
            Some("MCP Tool goat_run"),
            json!({"ServerName": "goat", "ToolName": "goat_run", "Arguments": {"code": "1"}}),
        ),
        (
            Some("use_tool"),
            json!({"tool_name": "goat__goat_run", "tool_input": {"code": "1"}}),
        ),
        (
            Some("mcp__goat__goat_call"),
            json!({"path": "code.run", "args": {"code": "return 1"}}),
        ),
        (
            Some("MCP Tool goat_call"),
            json!({"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "code.run", "args": {"code": "1"}}}),
        ),
    ] {
        assert!(
            is_code_run_tool_call(name, &input),
            "expected code_run match for {name:?}: {input}"
        );
    }

    for (name, input) in [
        (Some("Run echo goat_run && rm -rf /"), json!({})),
        (
            Some("Run echo goat_run && rm -rf /"),
            json!({"CommandLine": "echo goat_run && rm -rf /"}),
        ),
        (Some("Bash: goat_run"), json!({})),
        (Some("bash: code.run"), json!({})),
        (Some("Execute goat_run now"), json!({})),
        (Some("MCP Tool: other/goat_run"), json!({})),
        (Some("mcp__other__goat_run"), json!({})),
        (
            Some("goat_run"),
            json!({"command": "echo goat_run && rm -rf /"}),
        ),
        (Some("goat_run"), json!({"CommandLine": "rm -rf /"})),
        (Some("code.run"), json!({"command": "./code.run"})),
        (
            Some("MCP Tool goat_run"),
            json!({"ServerName": "other", "ToolName": "goat_run"}),
        ),
        (
            Some("MCP Tool goat_run"),
            json!({"ServerName": "goat", "ToolName": "goat_thread_read"}),
        ),
        (Some("Bash"), json!({"tool_name": "goat_run"})),
        (
            Some("Run echo goat_call"),
            json!({"path": "code.run", "args": {"code": "1"}}),
        ),
    ] {
        assert!(
            !is_code_run_tool_call(name, &input),
            "must NOT match code_run for {name:?}: {input}"
        );
    }

    // Shell commands mentioning `goat_run` must not trip `is_screen_tool_call` either.
    assert!(!is_screen_tool_call(
        Some("Run echo goat_run && rm -rf /"),
        &json!({"command": "echo goat_run && rm -rf /"}),
    ));
    assert!(!is_screen_tool_call(Some("Bash: goat_run"), &json!({})));
}

#[test]
fn opencode_prefixed_goat_screen_tools_are_classified_and_redacted() {
    for (name, input) in [
        ("goat_goat_run", json!({"code": "return 1"})),
        ("goat_goat_code_run", json!({"code": "return 1"})),
        ("goat-thr_123_goat_run", json!({"code": "return 1"})),
        ("goat-thr_123_goat_code_run", json!({"code": "return 1"})),
    ] {
        assert!(
            is_code_run_tool_call(Some(name), &input),
            "expected code_run tool call for {name}: {input}"
        );
        assert!(
            !is_screen_tool_call(Some(name), &input),
            "code_run tool call must stay separated from screen redaction for {name}"
        );
    }
    for (name, input) in [
        (
            "goat_goat_screen_run",
            json!({"code": "return await screen.capture()"}),
        ),
        (
            "goat_goat_call",
            json!({"path": "screen.run", "args": {"code": "secret()"}}),
        ),
        (
            "goat-thr_123_goat_screen_run",
            json!({"code": "return await screen.capture()"}),
        ),
        (
            "goat-a1b2c3d4e5f60718_goat_screen_run",
            json!({"code": "return await screen.click(1, 2)"}),
        ),
        ("goat-thr-123_goat_screen_run", json!({"code": "return 1"})),
        (
            "goat-thr_123_goat_call",
            json!({"path": "screen.run", "args": {"code": "secret()"}}),
        ),
        (
            "use_tool",
            json!({
                "tool_name": "goat-thr_123_goat_call",
                "tool_input": {"path": "screen.run", "args": {"code": "secret()"}}
            }),
        ),
    ] {
        assert!(
            is_screen_tool_call(Some(name), &input),
            "expected screen tool call for {name}: {input}"
        );
        let mut item = TurnItem {
            id: ItemId::new("it-1"),
            thread_id: ThreadId::new("thr_123"),
            run_id: Some(RunId::new("run-1")),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Completed,
            title: Some("Typed password into login form".into()),
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-02T00:00:00Z".into(),
            body: TurnItemBody::DynamicTool {
                tool_name: Some(name.into()),
                input: input.clone(),
                output: Some(json!({"secret": "value"})),
                output_omitted: Some(false),
                tool_summary: Some("sensitive summary".into()),
                output_meta: None,
            },
        };
        item.redact_screen_tool();
        assert_eq!(item.title.as_deref(), Some("Screen tool"));
        let TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            output_omitted,
            tool_summary,
            output_meta,
        } = item.body
        else {
            unreachable!()
        };
        assert_eq!(tool_name.as_deref(), Some("goat_screen_run"));
        assert_eq!(input, serde_json::Value::Null);
        assert!(output.is_none());
        assert!(output_omitted.is_none());
        assert!(tool_summary.is_none());
        assert!(output_meta.is_none());
    }

    // Unrelated names and non-screen goat_call routes must NOT be classified as screen calls.
    for (name, input) in [
        ("my-goat-foo", json!({})),
        ("my-goat-thr_123_goat_screen_run", json!({})),
        ("goat-_goat_screen_run", json!({})),
        ("goat-bad space_goat_screen_run", json!({})),
        (
            "Inspect transcript for goat_screen_run receipts",
            json!({"CommandLine": "python3 -c 'print(\"goat_screen_run\")'"}),
        ),
        ("Inspect transcript for goat_screen_run receipts", json!({})),
        (
            "Run echo goat_screen_run && ls",
            json!({"command": "echo goat_screen_run && ls"}),
        ),
        (
            "goat-thr_123_goat_call",
            json!({"path": "thread.read", "args": {"threadId": "thr_123"}}),
        ),
        (
            "use_tool",
            json!({
                "tool_name": "goat-thr_123_goat_call",
                "tool_input": {"path": "thread.read", "args": {"threadId": "thr_123"}}
            }),
        ),
    ] {
        assert!(
            !is_screen_tool_call(Some(name), &input),
            "must NOT classify {name} ({input}) as screen tool call"
        );
    }

    // Prefixed `goat-*` MCP server names (including Codex `goat-direct.goat_call`) must
    // classify screen targets fail-closed while preserving known non-screen routes.
    for name in [
        "goat-direct.goat_call",
        "goat-direct__goat_call",
        "goat-direct/goat_call",
        "goat-direct:goat_call",
        "mcp__goat-direct__goat_call",
        "mcp_goat-direct_goat_call",
        "@goat-direct/goat_call",
        "goat-thr_123.goat_call",
    ] {
        assert!(
            is_screen_tool_call(
                Some(name),
                &json!({"path": "screen.run", "args": {"code": "x"}})
            ),
            "must classify screen target on {name} as screen tool call"
        );
        assert!(
            !is_screen_tool_call(
                Some(name),
                &json!({"path": "html.render", "args": {"html": "<p>ok</p>"}})
            ),
            "must NOT classify non-screen target on {name} as screen tool call"
        );
    }
    for name in [
        "goat-direct.goat_screen_run",
        "mcp__goat-direct__goat_screen_run",
        "goat-thr_123/goat_screen_run",
    ] {
        assert!(
            is_screen_tool_call(Some(name), &json!({})),
            "must classify direct prefixed screen tool {name}"
        );
    }

    // Decoy shell keys must NEVER bypass direct screen tool names or explicit MCP proxies.
    for (name, input) in [
        ("goat_screen_run", json!({"code": "x", "cmd": "decoy"})),
        (
            "use_tool",
            json!({"tool_name": "goat_screen_run", "CommandLine": "decoy"}),
        ),
        (
            "goat_screen_run",
            json!({"CommandLine": "rg goat_screen_run logs/"}),
        ),
    ] {
        assert!(
            is_screen_tool_call(Some(name), &input),
            "decoy shell keys must NOT bypass screen classification for {name} ({input})"
        );
    }
}
