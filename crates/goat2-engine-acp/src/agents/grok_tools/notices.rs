//! Notices Grok puts into messages and tool calls: monitor output, subagent ends and subagent updates.

use super::*;

/// Ended monitors one injected message may report (round 7 part 4.1; v1 has no bound).
const MAX_ENDED_PER_MESSAGE: usize = 64;

/// v1 `extractXAiAcpBackgroundToolMutation` (xaiAcpExtension.ts:602-657): monitor output Grok
/// injects as user text. Unlike v1 (:635-655, which copies the message per match), the cleaned
/// message is built once and shared, a task gets one running mutation with all its lines in
/// order and at most one ended mutation, and at most [MAX_ENDED_PER_MESSAGE] tasks end per
/// message, so the work stays linear in the message (round 7 part 4.1).
pub fn background_tool_mutations(text: &str) -> Vec<BackgroundMutation> {
    let mut running: Vec<(String, String)> = Vec::new();
    let mut running_index: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for pattern in [&*MONITOR_EVENT, &*MONITOR_BATCH] {
        for captures in pattern.captures_iter(text) {
            let Some(task_id) = captures.get(1) else {
                continue;
            };
            let lines = captures.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            let index = *running_index
                .entry(task_id.as_str().to_owned())
                .or_insert_with(|| {
                    running.push((task_id.as_str().to_owned(), String::new()));
                    running.len() - 1
                });
            if !lines.is_empty() {
                running[index].1.push_str(lines);
                running[index].1.push('\n');
            }
        }
    }
    let mut mutations: Vec<BackgroundMutation> = running
        .into_iter()
        .map(|(task_id, output)| BackgroundMutation {
            task_id,
            status: BackgroundStatus::Running,
            append_output: output.into(),
        })
        .collect();
    let mut ended = std::collections::HashSet::new();
    let mut summary: Option<Arc<str>> = None;
    for captures in MONITOR_ENDED.captures_iter(text) {
        if ended.len() >= MAX_ENDED_PER_MESSAGE {
            break;
        }
        let whole = captures.get(0).expect("match");
        let Some(task_id) = captures.get(1) else {
            continue;
        };
        if !ended.insert(task_id.as_str()) {
            continue;
        }
        // Only the monitor header describes the outcome.
        let tail = text[whole.end()..].split('\n').next().unwrap_or("");
        let outcome = format!("{}{tail}", whole.as_str().trim());
        let summary = summary
            .get_or_insert_with(|| {
                let cleaned = SYSTEM_REMINDER.replace_all(text, "");
                let cleaned = cleaned.trim();
                if cleaned.is_empty() {
                    "Monitor ended.\n".into()
                } else {
                    format!("{cleaned}\n").into()
                }
            })
            .clone();
        let status = if EXITED_CODE_ZERO.is_match(&outcome) || ENDED_CLEANLY.is_match(&outcome) {
            BackgroundStatus::Completed
        } else if FAILURE_WORDS.is_match(&outcome) {
            BackgroundStatus::Failed
        } else {
            BackgroundStatus::Completed
        };
        mutations.push(BackgroundMutation {
            task_id: task_id.as_str().to_owned(),
            status,
            append_output: summary,
        });
    }
    mutations
}

/// v1 `stripLeadingBalancedParenGroup` (xaiAcpExtension.ts:659-672).
fn strip_leading_paren_group(text: &str) -> &str {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('(') {
        return trimmed;
    }
    let mut depth = 0i32;
    for (index, ch) in trimmed.char_indices() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                return trimmed[index + 1..].trim_start();
            }
        }
    }
    trimmed
}

/// v1 `extractXAiAcpSubagentEndNotice` (xaiAcpExtension.ts:674-689).
pub fn subagent_end_notice(text: &str) -> Option<SubagentEndNotice> {
    let captures = BACKGROUND_SUBAGENT.captures(text)?;
    let whole = captures.get(0)?;
    let child_session_id = captures.get(1)?.as_str().to_owned();
    // Skip balanced descriptor parentheses so nested titles cannot supply outcome verbs.
    let tail = strip_leading_paren_group(&text[whole.end()..]);
    let status = if COMPLETED_SUCCESSFULLY.is_match(tail) {
        TurnItemStatus::Completed
    } else if END_FAILURE.is_match(tail) {
        TurnItemStatus::Failed
    } else if END_COMPLETED.is_match(tail) {
        TurnItemStatus::Completed
    } else {
        return None;
    };
    Some(SubagentEndNotice {
        child_session_id,
        status,
    })
}

fn subagent_status(status: BackgroundStatus) -> TurnItemStatus {
    match status {
        BackgroundStatus::Running => TurnItemStatus::Running,
        BackgroundStatus::Completed => TurnItemStatus::Completed,
        BackgroundStatus::Failed => TurnItemStatus::Failed,
    }
}

/// Scope a subagent tool call's `native_task_id` by its spawning session ID when it originates
/// from a nested child session, preventing nested spawn failures from colliding with or erasing
/// the parent session's subagent link.
fn scoped_native_task_id(tool: &ToolState) -> String {
    let is_nested = tool
        .meta
        .as_ref()
        .and_then(|m| m.get(crate::agents::grok::NESTED_SUBAGENT_META_KEY))
        .and_then(Value::as_bool)
        == Some(true);
    if is_nested
        && let Some(spawning_session) = non_empty(
            tool.meta
                .as_ref()
                .and_then(|m| m.get(crate::agents::grok::SPAWNING_SESSION_META_KEY)),
        )
    {
        return format!("{spawning_session}:{}", tool.tool_call_id);
    }
    tool.tool_call_id.clone()
}

/// v1 `extractXAiAcpSubagentUpdate` (xaiAcpExtension.ts:792-859). Spawn ACKs return at once; the
/// subagent stays running until a child or hydration terminal.
pub fn subagent_update(tool: &ToolState) -> Option<SubagentUpdate> {
    let input = raw_input(tool);
    let output = tool_output_text(tool);
    let native_task_id = scoped_native_task_id(tool);

    if is_stop_subagent_tool(tool, input) {
        if tool.status.as_deref() == Some("failed") {
            return None;
        }
        let raw_out = raw_output(tool);
        let outcome = raw_out
            .and_then(|o| o.get("outcome"))
            .or_else(|| result_record(tool).and_then(|r| r.get("outcome")));
        if let Some(outcome) = outcome.and_then(Value::as_str)
            && !matches!(
                outcome,
                "killed"
                    | "stopped"
                    | "cancelled"
                    | "canceled"
                    | "already_exited"
                    | "already_stopped"
            )
        {
            return None;
        }
        let task_ids = task_ids_from_get_output(tool, input);
        let child = result_task_id(tool, output.as_deref())
            .or_else(|| task_ids.first().cloned())
            .or_else(|| child_session_id(output.as_deref()))?;
        let status = if tool.status.as_deref() == Some("completed") || is_cancelled_status(tool) {
            TurnItemStatus::Cancelled
        } else {
            TurnItemStatus::Running
        };
        return Some(SubagentUpdate {
            native_task_id,
            prompt: String::new(),
            title: None,
            model: None,
            status,
            child_session_id: Some(child),
            result: result_from_get_output(tool, output.as_deref()),
        });
    }

    if is_get_subagent_output_tool(tool, input) {
        if structured_task_id(tool).is_some_and(|id| !is_uuid(&id)) {
            return None;
        }
        let task_ids = task_ids_from_get_output(tool, input);
        let child = result_task_id(tool, output.as_deref())
            .or_else(|| task_ids.first().cloned())
            .or_else(|| child_session_id(output.as_deref()))?;
        let status = if is_cancelled_status(tool) {
            TurnItemStatus::Cancelled
        } else {
            subagent_status(status_from_get_output(tool, output.as_deref()))
        };
        return Some(SubagentUpdate {
            native_task_id,
            prompt: String::new(),
            title: None,
            model: None,
            status,
            child_session_id: Some(child),
            result: result_from_get_output(tool, output.as_deref()),
        });
    }

    if !is_spawn_or_task_tool(tool, input) {
        return None;
    }
    let child = child_session_id(output.as_deref());
    let async_ack = is_async_spawn_ack(output.as_deref());
    let legacy_result = output.as_deref().and_then(|output| {
        let cleaned = AGENT_ID_LINE.replace_all(output, "\n");
        let cleaned = SUBAGENT_ID_LINE.replace_all(&cleaned, "\n");
        let cleaned = cleaned.trim();
        (!cleaned.is_empty()).then(|| cleaned.to_owned())
    });
    let status = match tool.status.as_deref() {
        Some("failed") => TurnItemStatus::Failed,
        _ if async_ack => TurnItemStatus::Running,
        Some("completed") => TurnItemStatus::Completed,
        _ => TurnItemStatus::Running,
    };
    Some(SubagentUpdate {
        native_task_id,
        prompt: non_empty(input.and_then(|i| i.get("prompt"))).unwrap_or_default(),
        title: non_empty(input.and_then(|i| i.get("description"))),
        model: non_empty(input.and_then(|i| i.get("model"))),
        status,
        child_session_id: child,
        result: if async_ack { None } else { legacy_result },
    })
}
