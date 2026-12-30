use std::sync::Arc;

use goat2_contracts::TurnItemStatus;
use serde_json::{Value, json};

use super::super::Inner;
use super::super::state::{State, Tool, data, field, kind};
use crate::v2::events::js_text;
use crate::v2::project::{
    Projected, SubagentIds, ToolContext, project_tool_completion, project_tool_start,
};

impl Inner {
    /// `session.ts:644-667`: tool lifecycle events. False when the event is not a tool event this
    /// route handles (the projection then sees it).
    pub(super) fn route_tool(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        turn_id: &str,
    ) -> bool {
        let kind = kind(event);
        let tool_id = field(event, "id").unwrap_or_default().to_owned();
        let now = self.now();
        let Some(turn) = st.active.as_mut() else {
            return true;
        };
        match kind {
            "session.tool.input.started" => {
                if turn.completed_tools.contains(&tool_id) {
                    return true;
                }
                let name = field(event, "name").unwrap_or_default().to_owned();
                if name == "question" {
                    // Question tools surface via `form.created`; mark the tool id handled so
                    // later `session.tool.called`/`success`/`failed` frames are ignored cleanly
                    // instead of tripping the missing-start session error.
                    turn.completed_tools.insert(tool_id);
                } else {
                    let message_id = js_text(data(event).get("assistantMessageID"));
                    let subagent = name == "subagent";
                    turn.set_tool(
                        tool_id.clone(),
                        Tool {
                            name,
                            message_id,
                            input: json!({}),
                            child_id: None,
                            background: false,
                            ambiguous: false,
                            started_at: now,
                            texts: None,
                            early_report: None,
                        },
                    );
                    if subagent {
                        self.sink.subagent_update(
                            Some(turn_id),
                            &tool_id,
                            TurnItemStatus::Running,
                            None,
                            None,
                        );
                    }
                }
                true
            }
            "session.tool.called" => {
                if !turn.completed_tools.contains(&tool_id)
                    && let Some(tool) = turn.tool_mut(&tool_id)
                {
                    tool.input = data(event).get("input").cloned().unwrap_or(Value::Null);
                    let context = self.tool_context(turn_id, &tool_id, tool, now);
                    self.show_running(&context, None);
                }
                true
            }
            "session.tool.progress" => {
                if turn.completed_tools.contains(&tool_id) {
                    return true;
                }
                let metadata = data(event).get("metadata");
                let child = metadata
                    .and_then(|m| m.get("sessionID"))
                    .and_then(Value::as_str);
                let Some(tool) = turn.tool_mut(&tool_id) else {
                    return true;
                };
                let subagent = tool.name == "subagent";
                if let Some(child) = child {
                    tool.child_id = Some(child.to_owned());
                }
                if subagent {
                    let context = self.tool_context(turn_id, &tool_id, tool, now);
                    self.show_running(&context, metadata);
                }
                if let Some(child) = child {
                    st.add_child(child);
                    if subagent {
                        st.subagent_sessions.insert(tool_id, child.to_owned());
                    }
                }
                true
            }
            "session.tool.success" | "session.tool.failed" => {
                self.complete_tool(st, event, turn_id, &tool_id, now);
                true
            }
            _ => false,
        }
    }

    fn tool_context(&self, turn_id: &str, tool_id: &str, tool: &Tool, now: String) -> ToolContext {
        ToolContext {
            turn_id: turn_id.to_owned(),
            session_id: self.engine_ref.clone(),
            assistant_message_id: tool.message_id.clone(),
            tool_id: tool_id.to_owned(),
            name: tool.name.clone(),
            input: tool.input.clone(),
            now,
            started_at: Some(tool.started_at.clone()),
            title: None,
            todo_plan_id: Some(format!("{}:todo", self.engine_ref)),
            subagent: (tool.name == "subagent").then(|| SubagentIds {
                id: tool_id.to_owned(),
                instance_id: self.cfg.instance_id.as_str().to_owned(),
                child_thread_id: None,
            }),
        }
    }

    /// Show a called tool as a live row until its result comes.
    fn show_running(&self, context: &ToolContext, progress: Option<&Value>) {
        if let Some(row) = project_tool_start(context, progress) {
            self.sink.item_started(&context.turn_id, row);
        }
    }

    fn complete_tool(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        turn_id: &str,
        tool_id: &str,
        now: String,
    ) {
        let success = kind(event) == "session.tool.success";
        let metadata = data(event).get("metadata");
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        if turn.completed_tools.contains(tool_id) {
            return;
        }
        let Some(tool) = turn.tool_mut(tool_id) else {
            self.broken(st, "OpenCode 2 tool event has no matching start");
            return;
        };
        let child = metadata
            .and_then(|m| m.get("sessionID"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| tool.child_id.clone());
        if let Some(child) = &child {
            tool.child_id = Some(child.clone());
        }
        if tool.name == "subagent"
            && success
            && metadata
                .and_then(|m| m.get("status"))
                .and_then(Value::as_str)
                == Some("running")
        {
            tool.background = true;
        }
        let tool = tool.clone();
        if let Some(child) = &child {
            st.add_child(child);
            if tool.name == "subagent" {
                st.subagent_sessions
                    .insert(tool_id.to_owned(), child.clone());
            }
        }
        let context = self.tool_context(turn_id, tool_id, &tool, now);
        let Some(projected) = project_tool_completion(event, &context) else {
            self.broken(st, "OpenCode 2 tool result could not be projected");
            return;
        };
        for value in projected {
            match value {
                Projected::Item(value) => self.sink.item_completed(turn_id, value, None),
                Projected::SubagentRunning { subagent_id, title } => {
                    self.sink.subagent_update(
                        Some(turn_id),
                        &subagent_id,
                        TurnItemStatus::Running,
                        title.as_deref(),
                        None,
                    );
                }
            }
        }
        let early_end = st.early_ends.remove(tool_id);
        if tool.background {
            if let (Some(status), Some(child)) = (early_end, &child) {
                self.end_background_call(st, turn_id, tool_id, child, tool, status);
            }
            return;
        }
        if tool.name == "subagent" {
            let status = if success {
                TurnItemStatus::Completed
            } else if data(event)
                .get("error")
                .and_then(|e| e.get("type"))
                .and_then(Value::as_str)
                == Some("aborted")
            {
                TurnItemStatus::Interrupted
            } else {
                TurnItemStatus::Failed
            };
            self.sink.subagent_update(
                Some(turn_id),
                tool_id,
                status,
                tool.description().as_deref(),
                None,
            );
        }
        if let Some(turn) = st.active.as_mut() {
            turn.completed_tools.insert(tool_id.to_owned());
            turn.remove_tool(tool_id);
        }
    }
}
