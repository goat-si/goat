//! System shortcuts require explicit authorization even with strict input guards disabled.
use serde_json::{Map, Value};

use crate::cua::screen_error::{ScreenRunError, fail};

/// Input GOAT never sends on its own, with strict input guards on or off: anything into a web
/// app shim, and a destructive chord without \`destructive: true\` (the person asked for it).
pub(super) fn refusal(
    method: &str,
    args: &Map<String, Value>,
    bundle_id: Option<&str>,
) -> Option<ScreenRunError> {
    if let Some(error) = crate::cua::desktop::webapp_shim::refusal(bundle_id) {
        return Some(error);
    }
    if !matches!(method, "press_key" | "hotkey")
        || args.get("destructive") == Some(&Value::Bool(true))
    {
        return None;
    }
    let action = destructive_action(args)?;
    let mut error = fail(
        "permission_denied",
        format!(
            "This shortcut can {action}. Retry with {{ destructive: true }} only if the person asked for that action."
        ),
    );
    error.detail = Some("destructive_shortcut_requires_flag".to_owned());
    error.public_message = Some(
        "This shortcut can quit an app, log out, lock, restart or shut down the machine, or open system controls; nothing was sent.",
    );
    Some(error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostOs {
    MacOs,
    Windows,
    Linux,
}

pub(super) fn destructive_action_on(
    _os: HostOs,
    args: &Map<String, Value>,
) -> Option<&'static str> {
    destructive_action(args)
}

pub(super) fn destructive_action(args: &Map<String, Value>) -> Option<&'static str> {
    let (key, modifiers) = super::resolve_key_press(args);
    let has = |m: &str| modifiers.contains(m);
    // Any extra modifier is conservatively retained: adding fn or another modifier cannot
    // turn an authorized system shortcut into an unguarded one.
    match key.as_str() {
        "q" if has("ctrl") && has("cmd") => Some("lock the screen"),
        "q" if has("cmd") && has("shift") => Some("log out"),
        "q" if has("cmd") => Some("quit the app"),
        "escape" if has("cmd") && has("option") => Some("force quit an app"),
        "escape" if has("ctrl") && has("shift") => Some("open task manager"),
        "power" | "eject" if has("ctrl") && has("cmd") => Some("restart or shut down the machine"),
        "f4" if has("option") => Some("close the app"),
        // Every spelling of Delete the drivers accept: `del` and the keypad's `KP_Delete` stay
        // as written after canonicalization.
        "delete" | "forward_delete" | "del" | "kpdelete" if has("ctrl") && has("option") => {
            Some("open system security controls")
        }
        _ => None,
    }
}
