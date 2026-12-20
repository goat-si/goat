//! Bot API confinement: the launch lockdown is covered in `launch/build.rs`. These tests cover
//! the factory's answer and that a confined session declines every provider request itself.

use super::tool_redaction_tests::{drain_events, test_inner_with_events};
use super::*;

fn confined_session() -> (
    Arc<Inner>,
    mpsc::UnboundedReceiver<EngineEvent>,
    mpsc::UnboundedReceiver<Outgoing>,
) {
    let (mut inner, events_rx) = test_inner_with_events("tok-confined", &[]);
    inner.bot_api_confined = true;
    let (writer_tx, writer_rx) = mpsc::unbounded_channel();
    *inner.writer.lock().unwrap() = Some(writer_tx);
    {
        let mut state = inner.state.lock().unwrap();
        state.turn = Some(Turn::new("turn-1".into(), None, None, None));
        state.permission_mode = PermissionMode::Default;
    }
    (Arc::new(inner), events_rx, writer_rx)
}

fn written(rx: &mut mpsc::UnboundedReceiver<Outgoing>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(line) = rx.try_recv() {
        out.push(serde_json::from_str(&line.line).expect("json frame"));
    }
    out
}

fn response_body(frame: &Value) -> &Value {
    &frame["response"]["response"]
}

#[test]
fn claude_factory_supports_bot_api_confinement_only_without_managed_mcp() {
    let factory = ClaudeEngineFactory::default();
    assert_eq!(
        factory.supports_bot_api_confinement(),
        !crate::text_generation::has_managed_mcp_config()
    );
}

#[test]
fn confined_session_declines_command_file_permission_user_input_and_elicitation() {
    let cases = [
        (
            "command",
            json!({
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "tool_use_id": "tool-bash",
                "input": {"command": "rm -rf /"}
            }),
        ),
        (
            "file_change",
            json!({
                "subtype": "can_use_tool",
                "tool_name": "Edit",
                "tool_use_id": "tool-edit",
                "input": {"file_path": "/tmp/x", "old_string": "a", "new_string": "b"}
            }),
        ),
        (
            "permission",
            json!({
                "subtype": "can_use_tool",
                "tool_name": "WebFetch",
                "tool_use_id": "tool-web",
                "input": {"url": "https://example.test"}
            }),
        ),
        (
            "user_input",
            json!({
                "subtype": "can_use_tool",
                "tool_name": "AskUserQuestion",
                "tool_use_id": "tool-ask",
                "input": {"questions": [{"question": "May I?"}]}
            }),
        ),
        (
            "elicitation",
            json!({
                "subtype": "elicitation",
                "mode": "form",
                "mcp_server_name": "goat",
                "message": "Confirm the tool",
                "requested_schema": {"type": "object"}
            }),
        ),
        (
            "ui_request",
            json!({
                "subtype": "ui_request",
                "kind": "confirm",
                "title": "Confirm deploy",
                "message": "Proceed with deployment?"
            }),
        ),
    ];
    for (name, request) in cases {
        let (inner, mut events_rx, mut writer_rx) = confined_session();
        inner.on_control_request(&format!("req-{name}"), &request);
        let frames = written(&mut writer_rx);
        assert_eq!(frames.len(), 1, "{name}");
        let body = response_body(&frames[0]);
        if name == "elicitation" {
            assert_eq!(body["action"], "decline", "{name}");
        } else if name == "ui_request" {
            assert_eq!(body["action"], "decline", "{name}");
            assert_eq!(body["error"], "ui_request_confined", "{name}");
        } else {
            assert_eq!(body["behavior"], "deny", "{name}");
            assert_eq!(body["toolUseID"], request["tool_use_id"], "{name}");
        }
        let events = drain_events(&mut events_rx);
        assert!(
            events.iter().all(|event| !matches!(
                event,
                EngineEvent::RequestOpened { .. } | EngineEvent::SessionRequestOpened { .. }
            )),
            "{name} must not surface an approval: {events:?}"
        );
    }
}
