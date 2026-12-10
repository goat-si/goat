//! System shortcuts require explicit authorization even with strict input guards disabled.
use serde_json::{Map, Value};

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
