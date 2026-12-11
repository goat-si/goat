//! Cursor's subagents over `cursor-agent acp` (recorded from the installed cursor-agent 2026.09.18).
//!
//! - The parent's task tool call: `tool_call` with `title: "Task: <description>"`, `kind: "other"` and
//!   `rawInput: {_toolName: "task", prompt, description, subagentType}`; when it ends, `rawOutput` is
//!   `{durationMs, isBackground}` or `{error}` (`src/acp/tool-call-presentation.ts`).
//! - With `clientCapabilities._meta.subagents` in `initialize` (`src/acp/types.ts`), cursor-agent also
//!   streams the child: on the parent session `subagent_spawned {subagentSessionId, name, task,
//!   _meta.cursor.toolCallId}` and `subagent_state_update {subagentSessionId, state, _meta}` with
//!   `state` `completed`, `failed`, `cancelled` or `disconnected`; the child's own updates arrive with
//!   `sessionId = subagentSessionId` (the subagent publisher in cursor-agent's ACP bundle).
//!
//! [extract] reads the task call as a subagent; [session_event] binds the child session to it
//! (`_meta.cursor.toolCallId` is the task call's id) and reports the child's state.
use goat2_contracts::TurnItemStatus;
use goat2_engine_acp::SubagentSessionEvent;
use goat2_engine_acp::SubagentUpdate;
use goat2_engine_acp::items::ToolState;
use serde_json::Value;

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Cursor's task tool call as a subagent, or None for any other tool.
pub fn extract(tool: &ToolState) -> Option<SubagentUpdate> {
    let input = tool.raw_input.as_ref()?;
    if text(input, "_toolName") != Some("task") {
        return None;
    }
    let prompt = text(input, "prompt")?.to_owned();
    let output = tool.raw_output.as_ref();
    let error = output.and_then(|o| text(o, "error")).map(str::to_owned);
    let background = output.and_then(|o| o.get("isBackground")) == Some(&Value::Bool(true));
    let status = match tool.status.as_deref() {
        Some("failed") => TurnItemStatus::Failed,
        Some("completed") if error.is_some() => TurnItemStatus::Failed,
        Some("completed") if !background => TurnItemStatus::Completed,
        _ => TurnItemStatus::Running,
    };
    Some(SubagentUpdate {
        native_task_id: tool.tool_call_id.clone(),
        child_session_id: None,
        prompt,
        title: text(input, "description").map(str::to_owned),
        model: None,
        status,
        result: error,
    })
}

/// cursor-agent's `subagent_spawned` / `subagent_state_update` (`params` is the whole
/// `session/update` params object).
pub fn session_event(params: &Value) -> Option<SubagentSessionEvent> {
    let update = params.get("update")?;
    let parent = text(params, "sessionId").map(str::to_owned);
    let child = text(update, "subagentSessionId")?.to_owned();
    match text(update, "sessionUpdate")? {
        "subagent_spawned" => Some(SubagentSessionEvent::Delegation {
            child_session_id: child,
            parent_session_id: parent,
            delegation_id: text(update.get("_meta")?.get("cursor")?, "toolCallId")?.to_owned(),
            prompt: text(update, "task").unwrap_or_default().to_owned(),
        }),
        "subagent_state_update" => {
            let (status, result) = match text(update, "state")? {
                "completed" => (TurnItemStatus::Completed, None),
                "failed" => (TurnItemStatus::Failed, None),
                "cancelled" => (TurnItemStatus::Cancelled, None),
                "disconnected" => (
                    TurnItemStatus::Interrupted,
                    Some("Cursor lost the subagent before it finished.".to_owned()),
                ),
                _ => return None,
            };
            Some(SubagentSessionEvent::State {
                child_session_id: child,
                parent_session_id: parent,
                status,
                result,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(status: &str, output: Option<Value>) -> ToolState {
        let mut tool = ToolState {
            tool_call_id: "task-1".into(),
            ..ToolState::default()
        };
        tool.merge(
            &json!({"toolCallId":"task-1", "title":"Task: Explore the repo", "kind":"other",
            "status":status, "rawInput":{"_toolName":"task", "prompt":"Find the entry point",
            "description":"Explore the repo", "subagentType":"explore"}}),
        );
        if let Some(output) = output {
            tool.merge(&json!({"toolCallId":"task-1", "rawOutput":output}));
        }
        tool
    }

    #[test]
    fn the_task_tool_call_is_a_subagent() {
        let running = extract(&task("in_progress", None)).unwrap();
        assert_eq!(running.native_task_id, "task-1");
        assert_eq!(running.prompt, "Find the entry point");
        assert_eq!(running.title.as_deref(), Some("Explore the repo"));
        assert_eq!(running.status, TurnItemStatus::Running);
        let done = extract(&task("completed", Some(json!({"durationMs":12})))).unwrap();
        assert_eq!(done.status, TurnItemStatus::Completed);
        let background = extract(&task("completed", Some(json!({"isBackground":true})))).unwrap();
        assert_eq!(background.status, TurnItemStatus::Running);
        let failed = extract(&task("completed", Some(json!({"error":"boom"})))).unwrap();
        assert_eq!(
            (failed.status, failed.result.as_deref()),
            (TurnItemStatus::Failed, Some("boom"))
        );
        let mut other = ToolState::default();
        other.merge(&json!({"toolCallId":"x", "title":"Task: x", "rawInput":{"command":"ls"}}));
        assert!(extract(&other).is_none());
    }

    #[test]
    fn spawned_and_state_frames_bind_and_finish_the_child() {
        let spawned = json!({"sessionId":"root", "update":{"sessionUpdate":"subagent_spawned",
            "subagentSessionId":"agent-1", "name":"explore", "task":"Find the entry point",
            "capabilities":{}, "_meta":{"cursor":{"toolCallId":"task-1", "agentId":"agent-1"}}}});
        assert_eq!(
            session_event(&spawned),
            Some(SubagentSessionEvent::Delegation {
                child_session_id: "agent-1".into(),
                parent_session_id: Some("root".into()),
                delegation_id: "task-1".into(),
                prompt: "Find the entry point".into(),
            })
        );
        for (state, status) in [
            ("completed", TurnItemStatus::Completed),
            ("failed", TurnItemStatus::Failed),
            ("cancelled", TurnItemStatus::Cancelled),
            ("disconnected", TurnItemStatus::Interrupted),
        ] {
            let frame = json!({"sessionId":"root", "update":{"sessionUpdate":"subagent_state_update",
                "subagentSessionId":"agent-1", "state":state, "_meta":{"cursor":{"toolCallId":"task-1"}}}});
            let Some(SubagentSessionEvent::State {
                child_session_id,
                status: got,
                ..
            }) = session_event(&frame)
            else {
                panic!("{state}")
            };
            assert_eq!(
                (child_session_id.as_str(), got),
                ("agent-1", status),
                "{state}"
            );
        }
        assert!(
            session_event(
                &json!({"update":{"sessionUpdate":"subagent_spawned", "subagentSessionId":"a"}})
            )
            .is_none()
        );
        assert!(
            session_event(&json!({"update":{"sessionUpdate":"agent_message_chunk"}})).is_none()
        );
    }
}
