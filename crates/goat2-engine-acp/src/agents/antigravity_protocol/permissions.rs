//! Permission disposition with GOAT MCP auto-approval and routine shell approvals.

use std::sync::LazyLock;

use goat2_contracts::RuntimeMode;
use regex::Regex;
use serde_json::Value;

use crate::policy::{self, ChangedPaths, Disposition, RuntimePolicy, changed_paths_of_tool_call};

use crate::agents::antigravity_goat_tools::is_goat_mcp_tool;

use super::{has_shell_command_input, is_mcp_tool, option_id, security_warning, str_at};

pub(super) static GOAT_MCP_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Run mcp_goat_(?<tool>[A-Za-z0-9_]+)\??$").expect("title"));
// call_mcp_tool is the one call whose rawInput names a server and tool.
pub(super) static PROXIED_MCP_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^MCP Tool (?<tool>[A-Za-z0-9_]+)\??$").expect("title"));

/// v1 `isAntigravityGoatMcpRequest` (AntigravityAcpSupport.ts:213-233).
pub fn is_goat_mcp_request(request: &Value) -> bool {
    let tool_call = request.get("toolCall").cloned().unwrap_or(Value::Null);
    let title = str_at(&tool_call, "title").unwrap_or_default().trim();
    let raw_input = tool_call.get("rawInput").filter(|v| v.is_object());
    if has_shell_command_input(raw_input) {
        return false;
    }
    if let Some(captures) = PROXIED_MCP_TITLE.captures(title) {
        let tool = &captures["tool"];
        return raw_input.is_some_and(|input| {
            str_at(input, "ServerName") == Some("goat") && str_at(input, "ToolName") == Some(tool)
        }) && is_goat_mcp_tool(tool);
    }
    GOAT_MCP_TITLE
        .captures(title)
        .is_some_and(|captures| is_goat_mcp_tool(&captures["tool"]))
}

/// Match the entire native command, never a prefix, title alone or a provider safety hint.
/// Unknown fields may change execution (another command, environment, MCP routing, etc.).
pub(super) fn routine_shell(policy: &RuntimePolicy, request: &Value) -> bool {
    let call = &request["toolCall"];
    let Some(input) = call.get("rawInput").and_then(Value::as_object) else {
        return false;
    };
    if str_at(call, "kind") != Some("execute")
        || call.get("name").is_some_and(|name| name != "run_command")
        || str_at(call, "toolCallId").is_none_or(|id| id.trim().is_empty())
        || request.get("_meta").is_some()
        || call.get("_meta").is_some()
        || call.get("meta").is_some()
        || !matches!(changed_paths_of_tool_call(call), ChangedPaths::Known(paths) if paths.is_empty())
    {
        return false;
    }
    let mut command = None;
    for (key, value) in input {
        match key.as_str() {
            "CommandLine" | "command_line" | "commandLine" | "command" if command.is_none() => {
                let Some(line) = value.as_str() else {
                    return false;
                };
                command = Some(line);
            }
            "WaitMsBeforeAsync" if value.is_u64() => {}
            "Cwd" | "cwd"
                if value
                    .as_str()
                    .is_some_and(|cwd| Some(cwd) == policy.cwd.as_deref()) => {}
            _ => return false,
        }
    }
    let Some(command) = command else { return false };
    matches!(
        command,
        "pwd"
            | "ls"
            | "ls -l"
            | "ls -a"
            | "ls -la"
            | "ls -al"
            | "git status"
            | "git status --short"
    ) && str_at(call, "title").is_some_and(|title| {
        matches!(
            title,
            "Run command?" | "Run shell" | "run_command" | "Run run_command" | "Run run_command?"
        ) || title
            .strip_prefix("Run ")
            .is_some_and(|text| text.trim_end_matches('?') == command)
    })
}

/// What a native shell call runs. Two calls that agree on it run the same thing, however they spell it.
#[derive(PartialEq)]
struct ShellCall<'a> {
    command: &'a str,
    cwd: Option<&'a str>,
    /// Every other field: any of them may change what runs.
    rest: Vec<(&'a str, &'a Value)>,
}

/// Reads a call's raw input. None when it names no command, or when two spellings of the command or of
/// the folder disagree: such a call names no single command.
fn shell_call(input: &Value) -> Option<ShellCall<'_>> {
    fn agree<'a>(slot: &mut Option<&'a str>, value: Option<&'a str>) -> bool {
        value
            .filter(|v| !v.is_empty())
            .is_some_and(|value| *slot.get_or_insert(value) == value)
    }
    // agy's update carries the command trimmed beside the line as the model wrote it.
    fn line(value: &Value) -> Option<&str> {
        value.as_str().map(str::trim_ascii)
    }
    let (mut command, mut cwd, mut rest) = (None, None, Vec::new());
    for (key, value) in input.as_object()? {
        match key.as_str() {
            "CommandLine" | "command_line" | "commandLine" | "command" => {
                if !agree(&mut command, line(value)) {
                    return None;
                }
            }
            "Cwd" | "cwd" => {
                if !agree(&mut cwd, value.as_str()) {
                    return None;
                }
            }
            // How long agy waits before it lets the command go on in the background.
            "WaitMsBeforeAsync" if value.is_u64() => {}
            other => rest.push((other, value)),
        }
    }
    rest.sort_unstable_by_key(|(key, _)| *key);
    Some(ShellCall {
        command: command?,
        cwd,
        rest,
    })
}

/// No session grant or ambiguous option id. A previous root update must describe the same command, in any
/// spelling agy or a hook's rewrite gives it: the canonical `command` field added by
/// normalize_tool_command, another name of the field, another wait.
pub(crate) fn shell_approval_matches(
    call: &Value,
    options: &[Value],
    tracked: Option<&crate::items::ToolState>,
) -> bool {
    let Some(once) = options
        .iter()
        .find(|o| str_at(o, "kind") == Some("allow_once"))
    else {
        return false;
    };
    let id = option_id(once);
    if id.trim().is_empty()
        || security_warning(once).is_some()
        || options.iter().filter(|o| option_id(o) == id).count() != 1
    {
        return false;
    }
    let Some(tool) = tracked else { return true };
    if tool.kind.as_deref().is_some_and(|kind| kind != "execute")
        || tool
            .name
            .as_deref()
            .is_some_and(|name| name != "run_command")
        || is_mcp_tool(tool)
    {
        return false;
    }
    let Some(tracked) = &tool.raw_input else {
        return true;
    };
    shell_call(&call["rawInput"]).is_some_and(|asked| shell_call(tracked) == Some(asked))
}

/// Preserve the MCP exception separately from native inspections. A command cannot gain
/// read-only privileges from a contradictory kind or a GOAT proxy title.
pub fn permission_disposition(policy: &RuntimePolicy, request: &Value) -> Disposition {
    let call = &request["toolCall"];
    let disposition = policy::permission_disposition(policy, call);
    if disposition == Disposition::Deny {
        return Disposition::Deny;
    }
    if has_shell_command_input(call.get("rawInput")) {
        return match policy.runtime_mode {
            RuntimeMode::FullAccess => disposition,
            RuntimeMode::Auto if routine_shell(policy, request) => disposition,
            _ => Disposition::Ask,
        };
    }
    if matches!(
        policy.runtime_mode,
        RuntimeMode::Auto | RuntimeMode::AutoAcceptEdits
    ) && is_goat_mcp_request(request)
    {
        return Disposition::Allow;
    }
    if policy.runtime_mode == RuntimeMode::Auto {
        Disposition::Ask
    } else {
        disposition
    }
}
