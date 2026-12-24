//! The client-read repair, `update_steps` checklists as plan updates, and agy's native command fields.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::{
    TOOL_TEXT_LIMIT, bound_command_line, has_shell_command_input, is_structured_mcp_proxy,
    is_tool_update, str_at,
};

pub(super) const CLIENT_READ_TITLES: [&str; 2] =
    ["Running client_view_file", "Run client_view_file?"];

/// v1 `antigravityClientReadPath` (:406-416).
pub(super) fn client_read_path(update: &Value) -> Option<String> {
    if !CLIENT_READ_TITLES.contains(&str_at(update, "title")?) {
        return None;
    }
    let target = update
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|l| l.first())
        .and_then(|l| str_at(l, "path"))
        .or_else(|| {
            update
                .pointer("/rawInput/absolute_path")
                .and_then(Value::as_str)
        })?;
    (!target.is_empty()).then(|| target.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadOutcome {
    Served,
    Refused,
}

#[derive(Debug, Clone)]
pub(super) struct OpenRead {
    tool_call_id: String,
    path: String,
    outcome: Option<ReadOutcome>,
}

/// v1 `makeAntigravityReadRepair` (:418-480) for one session: the agent never completes a
/// subagent's `client_view_file` call and fails it with the next unrelated step error, so reads
/// GOAT served are reported completed.
#[derive(Debug, Default)]
pub struct ReadRepair {
    open: Vec<OpenRead>,
    /// The agent runs client tools in a background task, so its request can precede the call.
    early: Vec<(String, ReadOutcome)>,
}

impl ReadRepair {
    /// Earlier turns' rows are settled; their unanswered reads must not take credit.
    pub fn reset(&mut self) {
        self.open.clear();
        self.early.clear();
    }

    /// Each `fs/read_text_file` answers the oldest open read of its path. Returns the call a served
    /// read completes.
    pub fn attempted(&mut self, path: &str, served: bool) -> Option<String> {
        let outcome = if served {
            ReadOutcome::Served
        } else {
            ReadOutcome::Refused
        };
        if let Some(read) = self
            .open
            .iter_mut()
            .find(|r| r.path == path && r.outcome.is_none())
        {
            read.outcome = Some(outcome);
            return served.then(|| read.tool_call_id.clone());
        }
        self.early.push((path.to_owned(), outcome));
        None
    }

    pub fn repair(&mut self, mut params: Value) -> Value {
        let Some(update) = params.get("update").cloned() else {
            return params;
        };
        if !is_tool_update(&update) {
            return params;
        }
        let Some(id) = str_at(&update, "toolCallId").map(str::to_owned) else {
            return params;
        };
        if let Some(path) = client_read_path(&update)
            && !self.open.iter().any(|r| r.tool_call_id == id)
        {
            let outcome = self
                .early
                .iter()
                .position(|(p, _)| *p == path)
                .map(|index| self.early.remove(index).1);
            self.open.push(OpenRead {
                tool_call_id: id.clone(),
                path,
                outcome,
            });
        }
        let index = self.open.iter().position(|r| r.tool_call_id == id);
        let served = index.is_some_and(|i| self.open[i].outcome == Some(ReadOutcome::Served));
        match str_at(&update, "status") {
            Some("pending" | "in_progress") if served => {
                params["update"]["status"] = json!("completed");
            }
            Some(status @ ("completed" | "failed")) => {
                if let Some(i) = index {
                    self.open.remove(i);
                }
                if status == "failed" && served {
                    if let Some(object) = params["update"].as_object_mut() {
                        object.remove("rawOutput");
                    }
                    params["update"]["status"] = json!("completed");
                }
            }
            _ => {}
        }
        params
    }
}

/// v1 `antigravityUpdateSteps` (:738-761).
pub(super) fn update_steps(raw_input: Option<&Value>) -> Option<Vec<Value>> {
    let steps = raw_input?.get("steps")?.as_array()?;
    Some(
        steps
            .iter()
            .filter_map(|step| {
                let title = str_at(step, "title")?;
                let status = match step.get("status") {
                    Some(Value::String(s)) if s == "done" => "completed".to_owned(),
                    Some(Value::String(s)) => s.clone(),
                    _ => "pending".to_owned(),
                };
                Some(json!({"content": title, "priority": "medium", "status": status}))
            })
            .collect(),
    )
}

/// v1 `makeAntigravityUpdateStepsPlans` (:763-790): agy reports its checklist only as
/// `update_steps` tool calls; each carrying steps becomes a plan update, the rest are dropped.
#[derive(Debug, Default)]
pub struct UpdateStepsPlans {
    calls: HashSet<String>,
}

impl UpdateStepsPlans {
    /// None drops the update.
    pub fn apply(&mut self, params: Value) -> Option<Value> {
        let Some(update) = params.get("update") else {
            return Some(params);
        };
        if !is_tool_update(update) {
            return Some(params);
        }
        let key = format!(
            "{}\u{0}{}",
            str_at(&params, "sessionId").unwrap_or_default(),
            str_at(update, "toolCallId").unwrap_or_default()
        );
        let kind = update.get("kind");
        if str_at(update, "title") == Some("Run update_steps")
            && (kind.is_none_or(Value::is_null) || kind.and_then(Value::as_str) == Some("other"))
        {
            self.calls.insert(key.clone());
        }
        if !self.calls.contains(&key) {
            return Some(params);
        }
        if matches!(str_at(update, "status"), Some("completed" | "failed")) {
            self.calls.remove(&key);
        }
        let entries = update_steps(update.get("rawInput"))?;
        let mut params = params;
        params["update"] = json!({"sessionUpdate": "plan", "entries": entries});
        Some(params)
    }
}

/// v1 `normalizeAntigravityToolCall` command fields (:620-688), per update: agy names the command
/// `CommandLine` (or `command_line`, `commandLine`); GOAT reads `rawInput.command`, and a call
/// with a command and no kind is a command.
pub fn normalize_tool_command(mut params: Value) -> Value {
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return params;
    };
    if !matches!(
        update.get("sessionUpdate").and_then(Value::as_str),
        Some("tool_call" | "tool_call_update")
    ) {
        return params;
    }
    if let Some(input) = update.get_mut("rawInput").and_then(Value::as_object_mut) {
        let native = ["CommandLine", "command_line", "commandLine", "command"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| bound_command_line(c, TOOL_TEXT_LIMIT));
        if let Some(command) = native {
            if !input.get("command").is_some_and(Value::is_string) {
                input.insert("command".into(), Value::String(command));
            }
            if update.get("sessionUpdate").and_then(Value::as_str) == Some("tool_call")
                && update.get("kind").is_none_or(Value::is_null)
            {
                update.insert("kind".into(), json!("execute"));
            }
        }
    }
    // T3Code #48973: agy reports `run_command` as `completed` even when the shell exits non-zero.
    // An MCP tool's result is not a shell exit status, even under agy's `execute` proxy kind.
    // `normalize_session_update` may already have renamed GOAT's proxied calls (it always leaves a
    // rawInput). A bare result update with neither is judged as before.
    let mcp_proxy = is_structured_mcp_proxy(update)
        || (matches!(
            update.get("name").and_then(Value::as_str),
            Some("call_mcp_tool" | "goat_screen_run" | "goat_run" | "goat_call")
        ) && update.get("rawInput").is_some_and(Value::is_object)
            && !has_shell_command_input(update.get("rawInput")));
    if update.get("kind").and_then(Value::as_str) == Some("execute")
        && !mcp_proxy
        && update.get("status").and_then(Value::as_str) == Some("completed")
        && crate::items::command_exit_code(update.get("rawOutput")).is_some_and(|code| code != 0)
    {
        update.insert("status".into(), json!("failed"));
    }
    params
}
