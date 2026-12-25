//! AskUserQuestion questions and answers, TodoWrite steps, ExitPlanMode plans and approval
//! presentation.

use super::*;

/// v1 `claudeUserInputQuestions`: AskUserQuestion input as GOAT questions; the question text is
/// its id, as Claude keys answers by it.
pub fn user_input_questions(input: &Value) -> Vec<UserInputQuestion> {
    let Some(questions) = input.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    questions
        .iter()
        .enumerate()
        .filter_map(|(index, record)| {
            let question = record.get("question")?.as_str()?.trim().to_string();
            if question.is_empty() {
                return None;
            }
            let header = record
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Question {}", index + 1));
            let options = record
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(|option| {
                            let label = option.get("label")?.as_str()?.trim().to_string();
                            if label.is_empty() {
                                return None;
                            }
                            let description = option
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|d| !d.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| label.clone());
                            Some(UserInputOption {
                                label,
                                description,
                                value: None,
                                preview: option
                                    .get("preview")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(UserInputQuestion {
                id: question.clone(),
                header,
                question,
                options,
                multi_select: Some(
                    record.get("multiSelect").and_then(Value::as_bool) == Some(true),
                ),
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            })
        })
        .collect()
}

/// v1 `claudeSdkUserInputAnswers`: every answer as one string (lists joined with ", ").
pub fn sdk_answers(answers: &Map<String, Value>) -> Map<String, Value> {
    answers
        .iter()
        .map(|(question, answer)| {
            let text = match answer {
                Value::Array(values) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            (question.clone(), json!(text))
        })
        .collect()
}

/// v1 `claudeTodoSteps`.
pub fn todo_steps(input: &Value) -> Vec<PlanStep> {
    let Some(todos) = input.get("todos").and_then(Value::as_array) else {
        return Vec::new();
    };
    todos
        .iter()
        .enumerate()
        .filter_map(|(index, todo)| {
            let text = todo.get("content")?.as_str()?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let status = match todo.get("status").and_then(Value::as_str) {
                Some("completed") => PlanStepStatus::Completed,
                Some("in_progress") => PlanStepStatus::Running,
                _ => PlanStepStatus::Pending,
            };
            Some(PlanStep {
                id: format!("todo-{index}"),
                text,
                status,
                duration_anchor_at: None,
                duration_ms: None,
            })
        })
        .collect()
}

/// v1 `claudeProposedPlan`: ExitPlanMode's `plan` text.
pub fn proposed_plan(input: &Value) -> Option<String> {
    input
        .get("plan")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(str::to_owned)
}

/// Remove ANSI/VT control sequences (v1 `NodeUtil.stripVTControlCharacters`).
pub fn strip_vt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else if chars.peek() == Some(&']') {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\u{9b}' => {
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// v1 `claudeApprovalPresentation`: reason (when it adds something) and the no-standing-grant
/// options.
pub fn approval_presentation(
    prompt: &str,
    decision_reason: Option<&str>,
    suppress_always_allow_rule: bool,
) -> (Option<String>, Option<Vec<ApprovalOption>>) {
    let reason = strip_vt(decision_reason.unwrap_or_default())
        .trim()
        .to_string();
    let reason = (!reason.is_empty() && reason != prompt).then_some(reason);
    let options = suppress_always_allow_rule.then(|| {
        vec![
            ApprovalOption {
                decision: ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
            ApprovalOption {
                decision: ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
        ]
    });
    (reason, options)
}

/// Whether prompt is all a tool request would do: a Bash command in the sandbox, with nothing beside it that the prompt
/// does not show.
pub fn is_whole_command(tool_name: &str, request: &Value, prompt: &str) -> bool {
    let Some(input) = request.get("input").and_then(Value::as_object) else {
        return false;
    };
    tool_name == "Bash"
        && !prompt.trim().is_empty()
        && input.get("command").and_then(Value::as_str) == Some(prompt)
        && request.get("blocked_path").is_none_or(Value::is_null)
        && input.iter().all(|(key, value)| match key.as_str() {
            "command" | "description" | "timeout" | "run_in_background" => true,
            "dangerouslyDisableSandbox" => value == &Value::Bool(false),
            _ => value.is_null(),
        })
}

#[cfg(test)]
mod whole_command_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_sandboxed_bash_command_is_the_whole_action() {
        let whole = |tool: &str, input: Value, prompt: &str| {
            is_whole_command(
                tool,
                &json!({ "input": input, "decision_reason": "x" }),
                prompt,
            )
        };
        let command = json!({ "command": "npm test", "description": "Run tests", "timeout": 5000,
            "dangerouslyDisableSandbox": false });
        assert!(whole("Bash", command.clone(), "npm test"));
        assert!(!whole("Bash", command.clone(), "Run tests"), "a label");
        assert!(!whole("Monitor", command, "npm test"));
        assert!(!whole(
            "Bash",
            json!({ "command": "npm test", "dangerouslyDisableSandbox": true }),
            "npm test"
        ));
        assert!(!whole(
            "Bash",
            json!({ "command": "npm test", "somethingNew": 1 }),
            "npm test"
        ));
        assert!(!whole(
            "mcp__goat__goat_run",
            json!({ "code": "x" }),
            "Code mode"
        ));
        let blocked = json!({ "input": { "command": "cat /etc/x" }, "blocked_path": "/etc/x" });
        assert!(!is_whole_command("Bash", &blocked, "cat /etc/x"));
    }
}

/// v1 `claudeRemovalDecision`: under bypass, Claude's own removal safety check is answered with
/// a denial the model can act on, without asking the person.
pub fn removal_denial(
    tool_name: &str,
    bypass: bool,
    matched_ask_rule: bool,
    decision_reason: Option<&str>,
) -> Option<String> {
    let reason = strip_vt(decision_reason.unwrap_or_default())
        .trim()
        .to_string();
    let lower = reason.to_lowercase();
    // v1 /^Dangerous rm(?:dir)?\b/i
    let dangerous_rm = ["dangerous rmdir", "dangerous rm"].iter().any(|prefix| {
        lower.starts_with(prefix)
            && lower[prefix.len()..]
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
    });
    let matches = dangerous_rm
        || lower.contains("dangerous removal")
        || reason == "This shell -c script runs rm and could not be checked"
        || reason == "A permission rule denies a command in this shell -c script";
    if tool_name != "Bash" || !bypass || matched_ask_rule || !matches {
        return None;
    }
    Some(format!(
        "Claude Code's removal safety check denied this command; the user did not reject it. The command did not run. Do not bypass the check by splitting the removal, putting it in a script, or using another tool or shell. If the warning below supplies a safe rewrite, use it and let the same check evaluate it. Otherwise continue the rest of the task without the removal and tell the user what you needed to delete and why. Warning: {reason}"
    ))
}
