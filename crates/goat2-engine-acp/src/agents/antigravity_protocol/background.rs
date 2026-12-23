//! Background commands and tasks: native schedule tools, task ids, acknowledgements, completions and
//! wake notifications.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::flavor::{BackgroundMutation, BackgroundStatus};

use super::str_at;

pub(super) fn is_mcp_tool(tool: &crate::items::ToolState) -> bool {
    tool.meta
        .as_ref()
        .and_then(|m| m.get("is_mcp_tool_call"))
        .and_then(Value::as_bool)
        == Some(true)
}

pub(super) fn matches_native_tool_name(tool: &crate::items::ToolState, name: &str) -> bool {
    if tool
        .name
        .as_deref()
        .is_some_and(|n| n.trim().eq_ignore_ascii_case(name))
    {
        return true;
    }
    tool.title.as_deref().is_some_and(|title| {
        let trimmed = title.trim();
        trimmed.eq_ignore_ascii_case(name)
            || trimmed.eq_ignore_ascii_case(&format!("Run {name}"))
            || trimmed.eq_ignore_ascii_case(&format!("Running {name}"))
            || trimmed.eq_ignore_ascii_case(&format!("Run {name}?"))
    })
}

pub(super) static BACKGROUND_TASK_ID_PATTERNS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        Regex::new(r#"(?i)\btask\s*id\s*[:=]\s*["']?([A-Za-z0-9_./:-]+)["']?"#)
            .expect("task id kv pattern"),
        Regex::new(r#"(?i)\bas\s+task\s+["']?([A-Za-z0-9_./:-]+)["']?"#).expect("as task pattern"),
    ]
});

/// v1 `AntigravityProtocol.ts:91`: injected task completion message
/// (`Task id "<id>/task-<n>" finished with result:` or `failed with error:`).
pub(super) static TASK_FINISHED_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^Task id "([^"\r\n]+/task-\d+)" (finished with result|failed with error):"#)
        .expect("task finished pattern")
});

/// True for a non-failed Antigravity native `schedule` tool call (never an MCP tool or shell
/// command): `agy` keeps `session/prompt` open indefinitely while any native schedule timer or
/// cron is active, and leaves the `schedule` tool call `in_progress` until the timer fires
/// (v1 `AntigravityProtocol.ts:70`, `AntigravityScheduledWake.test.ts:9`).
pub fn is_native_schedule_tool(tool: &crate::items::ToolState) -> bool {
    if is_mcp_tool(tool)
        || tool.kind.as_deref() == Some("execute")
        || tool.status.as_deref() == Some("failed")
    {
        return false;
    }
    if tool
        .raw_input
        .as_ref()
        .and_then(|i| i.get("CommandLine"))
        .is_some_and(Value::is_string)
    {
        return false;
    }
    if matches_native_tool_name(tool, "schedule") {
        return true;
    }
    tool.raw_input.as_ref().is_some_and(|input| {
        input.get("Prompt").is_some_and(Value::is_string)
            && (input.get("DurationSeconds").is_some() || input.get("CronExpression").is_some())
    })
}

/// Task id of a completed non-daemon Antigravity `run_command` call that returned early and
/// continues running as a native background task holding `session/prompt` open until exit.
pub fn background_command_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if tool.status.as_deref() != Some("completed") {
        return None;
    }
    background_ack(tool).map(|id| id.unwrap_or_else(|| tool.tool_call_id.clone()))
}

/// v1 #3823 `extractAntigravityBackgroundTaskId`: the native task a `run_command` handed off to
/// (`Tool is running as a background task with task id: <session>/task-N`), whatever the call's
/// status, so the turn waits for the task's report (GOAT 1 #3822). Only a named task: one
/// without an id could never be matched to its report.
pub fn background_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if tool.status.as_deref() == Some("failed") {
        return None;
    }
    background_ack(tool).flatten()
}

/// A tool call's content text and its raw output text together: agy can report a task's end on
/// the call that started it, with the start ACK kept in rawOutput and the report in content
/// (v1 #3823 reads both).
pub(super) fn all_tool_text(tool: &crate::items::ToolState) -> String {
    let content = tool
        .content
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| str_at(entry, "type") == Some("content"))
        .filter_map(|entry| entry.pointer("/content/text").and_then(Value::as_str));
    let raw = tool
        .raw_output
        .as_ref()
        .and_then(crate::items::text_from_unknown);
    content
        .map(str::to_owned)
        .chain(raw)
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

/// The non-daemon native command call whose output says it went on as a background task, with
/// the task id it names (if any).
pub(super) fn background_ack(tool: &crate::items::ToolState) -> Option<Option<String>> {
    if is_mcp_tool(tool) {
        return None;
    }
    let is_command =
        tool.kind.as_deref() == Some("execute") || matches_native_tool_name(tool, "run_command");
    if !is_command {
        return None;
    }
    if tool.raw_input.as_ref().is_some_and(|input| {
        input.get("IsDaemon").and_then(Value::as_bool) == Some(true)
            || input.get("is_daemon").and_then(Value::as_bool) == Some(true)
    }) {
        return None;
    }
    if crate::items::command_exit_code(tool.raw_output.as_ref()).is_some() {
        return None;
    }
    let output = crate::items::final_output_text(tool)?;
    let lower = output.to_ascii_lowercase();
    if lower.contains("command exited with code")
        || !ended_background_command_tasks(&all_tool_text(tool)).is_empty()
    {
        // Finished, or already reporting its task's end: nothing left to wait for.
        return None;
    }
    if !(lower.contains("running in the background")
        || lower.contains("background task")
        || lower.contains("still running in background"))
    {
        return None;
    }
    let extracted = BACKGROUND_TASK_ID_PATTERNS.iter().find_map(|re| {
        re.captures(&output)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().trim_end_matches(['.', ',', ';', ')']).to_owned())
            .filter(|id| !id.is_empty())
    });
    Some(extracted)
}

/// v1 #3823 `extractAntigravityBackgroundTaskCompletion`: a finished command call that reports
/// on native background tasks (`Task id "<id>" finished with result:` / `failed with error:`).
pub fn background_task_completions(tool: &crate::items::ToolState) -> Vec<BackgroundMutation> {
    if is_mcp_tool(tool) || !tool.is_terminal() {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    ended_background_command_tasks(&all_tool_text(tool))
        .into_iter()
        .filter(|(task_id, _)| seen.insert(task_id.clone()))
        .map(|(task_id, status)| BackgroundMutation {
            task_id,
            status,
            append_output: std::sync::Arc::from(""),
        })
        .collect()
}

/// Task id when a completed native `manage_task` call killed a specific background task.
pub fn cleared_background_command_task_id(tool: &crate::items::ToolState) -> Option<String> {
    if is_mcp_tool(tool) || tool.status.as_deref() != Some("completed") {
        return None;
    }
    if !matches_native_tool_name(tool, "manage_task") {
        return None;
    }
    let input = tool.raw_input.as_ref()?;
    let is_kill = input
        .get("Action")
        .or_else(|| input.get("action"))
        .and_then(Value::as_str)
        .is_some_and(|action| action.trim().eq_ignore_ascii_case("kill"));
    if !is_kill {
        return None;
    }
    input
        .get("TaskId")
        .or_else(|| input.get("taskId"))
        .or_else(|| input.get("task_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Native background task ids reported finished in an injected user message
/// (v1 `AntigravityProtocol.ts:91`: `Task id "<id>" finished`).
pub fn finished_background_command_task_ids(text: &str) -> Vec<String> {
    ended_background_command_tasks(text)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

/// v1 #3823 `isAntigravityBackgroundTaskWakeNotification`: a message chunk that reports a native
/// background task's end (`Task id "<id>" finished with result:`), so a report arriving after the
/// run ended wakes the thread instead of being dropped. Agent messages only, as in v1: an injected
/// user message is how a held run learns the task ended, so it must reach the run.
pub fn is_background_task_wake_notification(params: &Value) -> bool {
    let Some(update) = params.get("update") else {
        return false;
    };
    if !matches!(
        str_at(update, "sessionUpdate"),
        Some("agent_message_chunk" | "agent_message")
    ) {
        return false;
    }
    let content = update.get("content");
    let text = match content {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| str_at(block, "text"))
            .collect::<Vec<_>>()
            .join(
                "
",
            ),
        Some(block) => str_at(block, "text").unwrap_or_default().to_owned(),
        None => String::new(),
    };
    !ended_background_command_tasks(&text).is_empty()
}

/// [finished_background_command_task_ids] with how each task ended.
pub fn ended_background_command_tasks(text: &str) -> Vec<(String, BackgroundStatus)> {
    TASK_FINISHED_PATTERN
        .captures_iter(text)
        .filter_map(|caps| {
            let id = caps
                .get(1)?
                .as_str()
                .trim_end_matches(['.', ',', ';', ')'])
                .to_owned();
            let failed = caps
                .get(2)
                .is_some_and(|m| m.as_str().starts_with("failed"));
            (!id.is_empty()).then_some((
                id,
                if failed {
                    BackgroundStatus::Failed
                } else {
                    BackgroundStatus::Completed
                },
            ))
        })
        .collect()
}
