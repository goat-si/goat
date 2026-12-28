//! Antigravity's `run_workflow` calls as child work.

use goat2_contracts::TurnItemStatus;
use serde_json::Value;

use super::antigravity_subagent::{
    child_session_id, subagent_model, subagent_output, trimmed_nonempty,
};
use crate::{flavor::SubagentUpdate, items::ToolState};

const WORKFLOW_TOOL: &str = "run_workflow";
/// The row of a workflow that names itself nowhere.
const WORKFLOW_TITLE: &str = "Antigravity workflow";

pub(super) fn is_workflow_call(tool: &ToolState) -> bool {
    let named = |name: Option<&str>| {
        name.map(str::trim).is_some_and(|name| {
            let name = name.strip_suffix('?').unwrap_or(name);
            ["Running ", "Run ", "Ran "]
                .into_iter()
                .find_map(|verb| name.strip_prefix(verb))
                .unwrap_or(name)
                == WORKFLOW_TOOL
        })
    };
    tool.kind.as_deref().is_none_or(|kind| kind == "other")
        && (named(tool.title.as_deref()) || named(tool.name.as_deref()))
        && tool
            .meta
            .as_ref()
            .and_then(|meta| meta.get("is_mcp_tool_call"))
            != Some(&Value::Bool(true))
}

/// A native workflow as one row of child work. An answer that names a conversation only started it, so the
/// row runs until that child ends. Any other answer is the workflow's own.
pub(super) fn workflow_update(tool: &ToolState) -> SubagentUpdate {
    let input = |keys: &[&str]| {
        let input = tool.raw_input.as_ref()?;
        keys.iter()
            .find_map(|key| trimmed_nonempty(input.get(*key)))
    };
    let child = child_session_id(tool);
    let status = match tool.status.as_deref() {
        Some("failed") => TurnItemStatus::Failed,
        Some("pending") => TurnItemStatus::Pending,
        Some("completed") if child.is_none() => TurnItemStatus::Completed,
        _ => TurnItemStatus::Running,
    };
    let ended = matches!(status, TurnItemStatus::Failed | TurnItemStatus::Completed);
    let title = input(&[
        "Name",
        "name",
        "WorkflowName",
        "workflow_name",
        "Workflow",
        "workflow",
    ])
    .unwrap_or_else(|| WORKFLOW_TITLE.to_owned());
    SubagentUpdate {
        native_task_id: tool.tool_call_id.clone(),
        child_session_id: child,
        prompt: input(&["Prompt", "prompt", "Input", "input", "Task", "task"])
            .unwrap_or_else(|| title.clone()),
        title: Some(title),
        model: subagent_model(tool),
        status,
        result: ended.then(|| subagent_output(tool)).flatten(),
    }
}
