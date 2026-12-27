//! What the running CLI says about itself in `system:init`.

use serde_json::Value;

use super::sanitize_subagent_name;

/// The newest `system:init` of the current process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeCliFacts {
    /// Whether ultracode is in effect. None when this CLI does not say.
    pub ultracode_active: Option<bool>,
    /// Why ultracode cannot take effect, when Claude says so.
    pub ultracode_unavailable: Option<String>,
    /// An interrupt answers with the messages that will still run.
    pub interrupt_receipt: bool,
    /// `background_tasks` also moves running shell commands to the background.
    pub background_tasks_moves_bash: bool,
}

impl ClaudeCliFacts {
    pub(super) fn from_init(message: &Value) -> Self {
        // Listed in `capabilities`; a plain field of that name counts too.
        let offers = |capability: &str| {
            message.get(capability).and_then(Value::as_bool) == Some(true)
                || message
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .is_some_and(|all| all.iter().any(|c| c.as_str() == Some(capability)))
        };
        let unavailable = message.get("ultracode_unavailable");
        Self {
            ultracode_active: message.get("is_ultracode_active").and_then(Value::as_bool),
            ultracode_unavailable: match unavailable {
                Some(Value::Bool(true)) => Some("unavailable".to_owned()),
                Some(Value::String(reason)) => sanitize_subagent_name(reason, 200),
                Some(Value::Object(detail)) => Some(
                    detail
                        .get("reason")
                        .and_then(Value::as_str)
                        .and_then(|reason| sanitize_subagent_name(reason, 200))
                        .unwrap_or_else(|| "unavailable".to_owned()),
                ),
                _ => None,
            },
            interrupt_receipt: offers("interrupt_receipt_v1"),
            background_tasks_moves_bash: offers("background_tasks_moves_bash_v1"),
        }
    }
}
