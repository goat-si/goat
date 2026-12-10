//! OpenCode 2 tool-event projections.

use serde_json::{Map, Value, json};

use crate::common::items::{ItemBase, item};

pub(super) mod completion;

/// Port of `apps/engine-helper/src/engines/opencode2/project.ts:50-63`.
pub(super) fn todo_list(
    metadata: &Value,
    session_id: &str,
    turn_id: &str,
    tool_id: &str,
    plan_id: Option<&str>,
    now: &str,
    started_at: Option<&str>,
) -> Option<Value> {
    let plan_id = plan_id.filter(|id| !id.is_empty())?;
    if session_id.is_empty() || turn_id.is_empty() || tool_id.is_empty() {
        return None;
    }
    let todos = metadata.get("todos")?.as_array()?;
    let mut steps = Vec::new();
    for (index, todo) in todos.iter().enumerate() {
        let content = todo.get("content")?.as_str()?;
        let status = todo.get("status")?.as_str()?;
        let status = match status {
            "cancelled" => continue,
            "pending" => "pending",
            "in_progress" => "running",
            "completed" => "completed",
            _ => return None,
        };
        let label = content.trim();
        steps.push(json!({"id":format!("{tool_id}:{}", index+1),"text":if label.is_empty() {format!("Todo {}", index+1)} else {label.to_owned()},"status":status}));
    }
    let base = ItemBase {
        id: tool_id,
        turn_id,
        driver: "opencode",
        native_id: Some(tool_id),
        strength: None,
        parent_item_id: None,
        status: None,
        title: Some("Todo list"),
        started_at,
        completed_at: None,
        now,
    };
    Some(item(
        &base,
        "todo_list",
        Map::from_iter([
            ("planId".into(), json!(plan_id)),
            ("steps".into(), json!(steps)),
        ]),
    ))
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
