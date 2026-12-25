use super::*;

#[test]
fn nested_routes_preserve_target_or_fail_closed() {
    for (arguments, expected, screen) in [
        (
            json!({"name":"surface.call", "input":{"tool":"html.render"}}),
            json!({"path":"html.render"}),
            false,
        ),
        (
            json!({"tool":"goat_call", "arguments":{"resource":"screen", "verb":"run", "args":{"code":"private"}}}),
            json!({"path":"screen.run"}),
            true,
        ),
        (json!({"path":"surface.call", "args":{}}), Value::Null, true),
        (
            json!({"path":"surface.call", "args":{"path":"html.render", "name":"screen.run"}}),
            Value::Null,
            true,
        ),
        (
            json!({"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}),
            Value::Null,
            true,
        ),
    ] {
        let TurnItemBody::DynamicTool {
            tool_name, input, ..
        } = tool_body(GOAT_CALL_TOOL, &arguments, None, false)
        else {
            panic!("expected dynamic tool")
        };
        assert_eq!(input, expected);
        assert_eq!(
            goat2_contracts::is_screen_tool_call(tool_name.as_deref(), &input),
            screen
        );
        // Every fail-closed row is redacted; an unresolved route is named as a goat_call.
        let expected_title =
            if goat2_contracts::is_unresolved_goat_call(tool_name.as_deref(), &input) {
                goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE
            } else {
                "Screen tool"
            };
        let mut item: goat2_contracts::TurnItem = serde_json::from_value(json!({
            "id":"item", "threadId":"thread", "ordinal":1, "status":"running",
            "title":"provider title", "updatedAt":"2026-11-30T00:00:00Z",
            "type":"dynamic_tool", "toolName":tool_name, "input":input
        }))
        .unwrap();
        item.redact_screen_tool();
        assert_eq!(item.title.as_deref() == Some(expected_title), screen);
    }
}
