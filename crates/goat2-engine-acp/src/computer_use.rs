//! Agents that bring their own computer use, beside GOAT's desktop control.
//!
//! Both move the one mouse, type into the one focused window and raise windows over each other. While GOAT
//! controls the desktop, an agent's own `computer` call is either approved with a warning on its card or
//! refused, as the person set for that agent ([ComputerUseArbitration]). GOAT can only do this for a call
//! the agent asks permission for.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::items::ToolState;

/// What to do with an agent's own `computer` call while GOAT controls the desktop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComputerUseArbitration {
    /// Say on the approval that both would act at once. A call no approval is needed for goes ahead with a
    /// notice in the thread.
    #[default]
    Warn,
    /// Refuse the call.
    Deny,
    /// Treat it like any other call.
    Off,
}

impl ComputerUseArbitration {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "warn" => Some(Self::Warn),
            "deny" => Some(Self::Deny),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Whether GOAT's desktop control runs on this computer now. Called under the session lock: it must only read.
pub type DesktopControlProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// On the approval of a call that would act beside GOAT's desktop control.
pub(crate) const DESKTOP_SHARED_WARNING: &str = "GOAT is controlling this desktop now. If you allow this, both will use the same mouse, keyboard and window focus.";
/// In the thread, for a call that needed no approval.
pub(crate) const DESKTOP_SHARED_NOTICE: &str = "The agent is using its own computer control while GOAT is controlling this desktop. Both use the same mouse, keyboard and window focus.";
/// Why a call was refused.
pub(crate) const DESKTOP_BUSY_REASON: &str =
    "GOAT is controlling this desktop, and this agent is set not to use it at the same time";

const MAX_APP_CHARS: usize = 80;
const MAX_ACTION_CHARS: usize = 40;

/// An agent's own computer use call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComputerCall {
    pub action: Option<String>,
    pub app: Option<String>,
}

impl ComputerCall {
    pub fn title(&self) -> String {
        let mut title = "Computer use".to_owned();
        if let Some(action) = &self.action {
            title.push_str(": ");
            title.push_str(action);
        }
        if let Some(app) = &self.app {
            title.push_str(" in ");
            title.push_str(app);
        }
        title
    }
}

/// One line of at most `max` characters, without control characters.
fn one_line(text: &str, max: usize) -> Option<String> {
    let spaced: String = text
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = words.chars().take(max).collect();
    (!cut.is_empty()).then_some(cut)
}

fn field(object: Option<&Value>, keys: &[&str], max: usize) -> Option<String> {
    let object = object?;
    keys.iter()
        .find_map(|key| object.get(key)?.as_str())
        .and_then(|text| one_line(text, max))
}

/// The call, when `tool` is the agent's own `computer` tool. A tool of an MCP server with that name is not.
pub fn computer_call(tool: &ToolState) -> Option<ComputerCall> {
    let meta = tool.meta.as_ref();
    let named = |name: Option<&str>| {
        name.is_some_and(|name| matches!(name.trim(), "computer" | "computer_use"))
    };
    let inferred = meta
        .and_then(|meta| meta.get("cognition.ai/inferenceToolName"))
        .and_then(Value::as_str);
    if !(named(tool.name.as_deref()) || named(inferred))
        || meta.and_then(|meta| meta.get("is_mcp_tool_call")) == Some(&Value::Bool(true))
    {
        return None;
    }
    let input = tool.raw_input.as_ref();
    Some(ComputerCall {
        action: field(input, &["action"], MAX_ACTION_CHARS).map(|action| action.replace('_', " ")),
        app: field(
            meta,
            &[
                "cognition.ai/targetApplication",
                "targetApplication",
                "application",
            ],
            MAX_APP_CHARS,
        )
        .or_else(|| field(input, &["application", "app"], MAX_APP_CHARS)),
    })
}

/// Name a `computer` call by what it does. A title the agent wrote itself stays.
pub fn normalize_computer_call(mut tool: ToolState) -> ToolState {
    let Some(call) = computer_call(&tool) else {
        return tool;
    };
    let generic = tool
        .title
        .as_deref()
        .is_none_or(|title| matches!(title.trim(), "" | "Tool" | "computer" | "computer_use"));
    if generic {
        tool.title = Some(call.title());
    }
    tool.name.get_or_insert_with(|| "computer".to_owned());
    tool.kind.get_or_insert_with(|| "other".to_owned());
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(name: Option<&str>, meta: Value, input: Value) -> ToolState {
        ToolState {
            tool_call_id: "c".into(),
            name: name.map(str::to_owned),
            meta: Some(meta),
            raw_input: Some(input),
            ..ToolState::default()
        }
    }

    #[test]
    fn only_the_agents_own_computer_tool_counts() {
        let call = computer_call(&tool(
            Some("computer"),
            json!({}),
            json!({"action": "left_click", "app": "Example Browser"}),
        ))
        .unwrap();
        assert_eq!(call.title(), "Computer use: left click in Example Browser");
        assert!(computer_call(&tool(Some("computer_lab"), json!({}), json!({}))).is_none());
        let mcp = json!({"is_mcp_tool_call": true});
        assert!(computer_call(&tool(Some("computer"), mcp, json!({}))).is_none());
    }

    #[test]
    fn an_app_name_is_one_short_line() {
        let long = format!("A\u{0}B\nC{}", "x".repeat(200));
        let call = computer_call(&tool(
            Some("computer"),
            json!({"application": long}),
            json!({}),
        ));
        let app = call.unwrap().app.unwrap();
        assert!(
            app.starts_with("A B Cx") && app.chars().count() == MAX_APP_CHARS,
            "{app}"
        );
    }
}
