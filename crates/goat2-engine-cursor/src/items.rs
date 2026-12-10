//! Cursor item builders, mirroring apps/engine-helper/src/items.ts:62-109 and
//! apps/engine-helper/src/engines/cursor/projection.ts:150-210.
use crate::{
    projection::TurnContext,
    wire::{ToolCall, ToolResult},
};
use goat2_contracts::{
    NativeItemRef, NativeRefStrength, PlanStep, PlanStepStatus, SubagentOrigin, TurnItem,
    TurnItemBody, TurnItemStatus,
};
use serde_json::Value;

pub(crate) fn item(
    ctx: &TurnContext,
    ordinal: u32,
    id: String,
    native_id: String,
    status: TurnItemStatus,
    body: TurnItemBody,
) -> TurnItem {
    let now = goat2_engine_api::now_rfc3339();
    let completed_at = if status == TurnItemStatus::Running {
        None
    } else {
        Some(now.clone())
    };
    TurnItem {
        id: id.into(),
        thread_id: ctx.thread_id.clone(),
        run_id: None,
        provider_thread_id: Some(ctx.engine_ref.clone()),
        provider_turn_id: Some(ctx.turn_id.clone()),
        native_item_ref: Some(NativeItemRef {
            driver: "cursor".into(),
            native_id: Some(native_id),
            strength: NativeRefStrength::Strong,
            fingerprint: None,
            ordinal: None,
        }),
        parent_item_id: None,
        ordinal,
        status,
        title: None,
        started_at: None,
        completed_at,
        updated_at: now,
        body,
    }
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
fn number(v: &Value, key: &str) -> Option<u32> {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}
fn output_value(value: &Value) -> (Option<Value>, Option<bool>) {
    match serde_json::to_vec(value) {
        Ok(encoded) if encoded.len() <= goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES => {
            (Some(value.clone()), None)
        }
        _ => (None, Some(true)),
    }
}
fn task_result(value: &Value) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(steps) = value.get("conversationSteps").and_then(Value::as_array) {
        for step in steps {
            let message = if text(step, "type") == "assistantMessage" {
                step.get("message")
            } else {
                step.get("assistantMessage")
            };
            if let Some(text) = message
                .and_then(|m| m.get("text"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                parts.push(text);
            }
        }
    }
    if let Some(suffix) = value
        .get("resultSuffix")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        parts.push(suffix);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}
fn patch(path: &str, content: &str) -> (Option<String>, Option<bool>, u32) {
    let path = path.trim_start_matches('/');
    let path = if path.is_empty() { "file" } else { path };
    let normalized = content.replace("\r\n", "\n");
    let trailing = normalized.ends_with('\n');
    let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let lines: Vec<_> = if normalized.is_empty() {
        Vec::new()
    } else {
        body.split('\n').collect()
    };
    let mut parts = vec![
        format!("diff --git a/{path} b/{path}"),
        "new file mode 100644".into(),
        "--- /dev/null".into(),
        format!("+++ b/{path}"),
    ];
    if !lines.is_empty() {
        parts.push(format!("@@ -0,0 +1,{} @@", lines.len()));
        parts.extend(lines.iter().map(|l| format!("+{l}")));
        if !trailing {
            parts.push("\\ No newline at end of file".into());
        }
    }
    let p = parts.join("\n");
    let count = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    if p.len() > 64 * 1024 {
        (None, Some(true), count)
    } else {
        (Some(p), None, count)
    }
}
pub(crate) fn tool_body(
    ctx: &TurnContext,
    id: &str,
    call: &ToolCall,
    completed: bool,
) -> TurnItemBody {
    let args = &call.args;
    let result = if completed {
        match &call.result {
            Some(ToolResult::Success(v)) => Some(v),
            _ => None,
        }
    } else {
        None
    };
    match call.name.as_str() {
        "shell" => {
            let output = result
                .map(|v| {
                    let direct = text(v, "output");
                    if !direct.is_empty() {
                        direct.to_owned()
                    } else {
                        [text(v, "stdout"), text(v, "stderr")]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                })
                .filter(|s| !s.is_empty());
            let (output, output_omitted) = match output {
                Some(s) => {
                    let (v, omitted) = output_value(&Value::String(s));
                    (v.and_then(|v| v.as_str().map(str::to_owned)), omitted)
                }
                None => (None, None),
            };
            TurnItemBody::CommandExecution {
                input: text(args, "command").into(),
                command_actions: None,
                output,
                output_omitted,
                output_indicates_failure: None,
                exit_code: result
                    .and_then(|v| v.get("exitCode"))
                    .and_then(Value::as_i64)
                    .and_then(|v| i32::try_from(v).ok()),
            }
        }
        "edit" | "write" | "delete" => {
            let mut patch_value = None;
            let mut omitted = None;
            let mut additions = result.and_then(|v| number(v, "linesAdded"));
            let deletions = result.and_then(|v| number(v, "linesRemoved"));
            if call.name == "write"
                && result.is_some()
                && args.get("fileText").and_then(Value::as_str).is_some()
            {
                let (p, o, n) = patch(text(args, "path"), text(args, "fileText"));
                patch_value = p;
                omitted = o;
                additions = result.and_then(|v| number(v, "linesCreated")).or(Some(n));
            }
            TurnItemBody::FileChange {
                file_name: text(args, "path").into(),
                additions,
                deletions: if call.name == "write" && result.is_some() {
                    Some(0)
                } else {
                    deletions
                },
                diff_str: result
                    .and_then(|v| v.get("diffString"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                patch: patch_value,
                patch_omitted: omitted,
                changes: None,
            }
        }
        "updateTodos" | "todo" => {
            let todos = result
                .and_then(|v| v.get("todos"))
                .or_else(|| args.get("todos"))
                .and_then(Value::as_array);
            let steps = todos
                .into_iter()
                .flatten()
                .filter(|t| {
                    text(t, "status") != "cancelled" && !text(t, "content").trim().is_empty()
                })
                .enumerate()
                .map(|(i, t)| PlanStep {
                    id: format!("todo-{}", i + 1),
                    text: text(t, "content").into(),
                    status: match text(t, "status") {
                        "inProgress" => PlanStepStatus::Running,
                        "completed" => PlanStepStatus::Completed,
                        _ => PlanStepStatus::Pending,
                    },
                    duration_anchor_at: None,
                    duration_ms: None,
                })
                .collect();
            TurnItemBody::TodoList {
                plan_id: id.into(),
                steps,
                explanation: None,
            }
        }
        "task" => TurnItemBody::Subagent {
            subagent_id: args
                .get("agentId")
                .and_then(Value::as_str)
                .unwrap_or(&call.call_id)
                .into(),
            origin: SubagentOrigin::ProviderNative,
            driver: "cursor".into(),
            provider_instance_id: ctx.instance_id.to_string(),
            child_thread_id: None,
            child_session_id: None,
            model: None,
            duration_ms: None,
            prompt: text(args, "prompt").into(),
            progress: None,
            result: result.and_then(task_result),
        },
        name => {
            let tool_name = match name {
                "read" => "Read".into(),
                "mcp" => format!(
                    "mcp__{}__{}",
                    args.get("providerIdentifier")
                        .or_else(|| args.get("server"))
                        .and_then(Value::as_str)
                        .unwrap_or("mcp"),
                    args.get("toolName")
                        .or_else(|| args.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                ),
                _ => name.to_string(),
            };
            let input = if name == "mcp" {
                args.get("args")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}))
            } else {
                args.clone()
            };
            let (output, output_omitted) = result.map(output_value).unwrap_or((None, None));
            TurnItemBody::DynamicTool {
                tool_name: Some(tool_name),
                input,
                output,
                output_omitted,
                tool_summary: None,
                output_meta: None,
            }
        }
    }
}
pub(crate) fn failed(call: &ToolCall) -> bool {
    match &call.result {
        Some(ToolResult::Failure { .. }) => true,
        Some(ToolResult::Success(v)) => {
            (call.name == "shell"
                && v.get("exitCode")
                    .and_then(Value::as_i64)
                    .is_some_and(|n| n != 0))
                || (call.name == "mcp" && v.get("isError").and_then(Value::as_bool) == Some(true))
        }
        None => false,
    }
}
