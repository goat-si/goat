//! Port of the read-only call rules and the messages computer use needs from v1
//! apps/server/src/cua/ComputerUseLeaseMessages.ts @ 916b5ccc1b2. The rest of that file words the
//! v1 lease proxy's refusals; GOAT 2's leases (cua::leases) answer with their own static codes.

use serde_json::Value;

/// Tools that only read. One the driver already had when a pause or Stop cut it off changed
/// nothing on the screen; any other tool, a script or batch included, may have acted.
const READ_ONLY_TOOLS: &[&str] = &[
    "check_permissions",
    "health_report",
    "get_guide",
    "list_apps",
    "list_windows",
    "list_menu_bar_extras",
    "get_accessibility_tree",
    "get_window_state",
    "wait_for_window_settle",
    "get_screen_size",
    "get_cursor_position",
    "verify_state",
    "zoom",
    "get_session",
    "list_sessions",
    "get_agent_cursor_state",
    "get_config",
];

/// Reads allowed while the lease stream reconnects. None shows window content or pixels.
pub const TRANSPORT_SAFE_TOOLS: &[&str] = &[
    "check_permissions",
    "health_report",
    "get_guide",
    "get_config",
    "get_screen_size",
    "get_cursor_position",
    "get_agent_cursor_state",
    "get_session",
    "list_sessions",
];

/// menu_bar_extras shares one tool between reads and presses: system finds SystemUIServer and
/// list names status items, while open, click and close press them.
pub fn reads_menu_bar_extras(tool: Option<&str>, args: Option<&Value>) -> bool {
    if tool != Some("menu_bar_extras") {
        return false;
    }
    let operation = args
        .filter(|a| a.is_object() || a.is_array())
        .and_then(|a| a.get("operation"));
    matches!(operation.and_then(Value::as_str), Some("system" | "list"))
}

/// Whether one call only reads, judged by its tool and, for menu_bar_extras, its operation.
pub fn is_read_only_call(tool: Option<&str>, args: Option<&Value>) -> bool {
    tool.is_some_and(|t| READ_ONLY_TOOLS.contains(&t)) || reads_menu_bar_extras(tool, args)
}

pub const MAY_HAVE_ACTED: &str = "This call was already with the driver when it was cut off, so it may already have acted. Never resend it unchanged, and observe the window before any later action.";
pub const READ_CUT_OFF: &str =
    "This read was cut off before it answered and changed nothing; read again before acting.";

/// LEASE_END_MESSAGES.stopped.
pub const LEASE_END_STOPPED: &str =
    "A person pressed Stop on this thread. Do not continue on the screen in this turn.";
/// PAUSE_STATE.screen_locked.
pub const PAUSE_STATE_SCREEN_LOCKED: &str = "The screen is locked, so computer use is paused";
/// PAUSE_NEXT.screen_locked.
pub const PAUSE_NEXT_SCREEN_LOCKED: &str =
    "Do not retry; wait for the person to unlock the screen and hand control back.";
/// PAUSE_MESSAGES.screen_locked (pauseMessage("screen_locked")).
pub const PAUSE_MESSAGE_SCREEN_LOCKED: &str = "The screen is locked, so computer use is paused and your call did not run. Do not retry; wait for the person to unlock the screen and hand control back.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn read_only_calls() {
        assert!(is_read_only_call(Some("get_window_state"), None));
        assert!(!is_read_only_call(Some("click"), None));
        assert!(!is_read_only_call(None, None));
        let list = json!({"operation": "list"});
        let click = json!({"operation": "click"});
        assert!(is_read_only_call(Some("menu_bar_extras"), Some(&list)));
        assert!(!is_read_only_call(Some("menu_bar_extras"), Some(&click)));
        assert!(!is_read_only_call(Some("menu_bar_extras"), None));
        assert_eq!(
            PAUSE_MESSAGE_SCREEN_LOCKED,
            format!(
                "{PAUSE_STATE_SCREEN_LOCKED} and your call did not run. {PAUSE_NEXT_SCREEN_LOCKED}"
            )
        );
    }
}
