//! System shortcuts require explicit authorization even with strict input guards disabled.
//!
//! The chords are matched per host OS on the key and modifiers [super::resolve_key_press] gives
//! (hidden characters removed, numeric keysyms and every driver modifier spelling resolved), so
//! `lcmd`, `keysym:0x71` or a zero-width mark cannot dress cmd+q up as something else. The
//! driver runs on the host's own machine, so the host's OS is the one whose shortcuts matter: the
//! Super/Windows key reads as `cmd`, and super+L locks Windows and Linux while cmd+L is the
//! address bar on macOS.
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
        "This shortcut can quit or switch apps, log out, lock, restart or shut down the machine, or open system controls; nothing was sent.",
    );
    Some(error)
}

/// Evaluates cached live AX menubar shortcuts for a bound window as an additive guard above
/// [refusal] (which remains the mandatory static floor).
pub(crate) fn menubar_refusal(
    method: &str,
    args: &Map<String, Value>,
    cache: Option<&crate::cua::desktop::menubar_shortcuts::MenubarShortcutCache>,
) -> Option<ScreenRunError> {
    if !matches!(method, "press_key" | "hotkey")
        || args.get("destructive") == Some(&Value::Bool(true))
    {
        return None;
    }
    let cache = cache?;
    let (key, modifiers) = super::resolve_key_press(args);
    let mods: Vec<String> = modifiers.into_iter().collect();
    let matched = cache.matches_destructive(&key, &mods)?;
    let mut error = fail(
        "permission_denied",
        format!(
            "This shortcut triggers destructive menu item '{}' in the app menubar. Retry with {{ destructive: true }} only if the person asked for that action.",
            matched.title
        ),
    );
    error.detail = Some("destructive_menubar_shortcut_requires_flag".to_owned());
    error.public_message =
        Some("This shortcut triggers a destructive menu item in the target app; nothing was sent.");
    Some(error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostOs {
    MacOs,
    Windows,
    Linux,
}

impl HostOs {
    pub(crate) fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

pub(super) fn destructive_action(args: &Map<String, Value>) -> Option<&'static str> {
    destructive_action_on(HostOs::current(), args)
}

pub(crate) fn destructive_action_on(os: HostOs, args: &Map<String, Value>) -> Option<&'static str> {
    let (key, modifiers) = super::resolve_key_press(args);
    let has = |m: &str| modifiers.contains(m);
    let any_modifier = ["cmd", "ctrl", "option", "shift"].iter().any(|m| has(m));
    let pc = matches!(os, HostOs::Windows | HostOs::Linux);
    let linux = os == HostOs::Linux;
    // Any extra modifier is conservatively retained: adding fn or another modifier cannot
    // turn an authorized system shortcut into an unguarded one.
    match key.as_str() {
        "q" if has("ctrl") && has("cmd") => Some("lock the screen"),
        "q" if has("cmd") && has("shift") => Some("log out"),
        "q" if has("cmd") => Some("quit the app"),
        "l" if pc && has("cmd") => Some("lock the screen"),
        "escape" if has("cmd") && has("option") => Some("force quit an app"),
        "escape" if has("ctrl") && has("shift") => Some("open task manager"),
        "power" | "eject" if has("ctrl") && has("cmd") => Some("restart or shut down the machine"),
        "power" | "sleep" => Some("sleep or shut down the machine"),
        "eject" if any_modifier => Some("sleep, lock or shut down the machine"),
        "logoff" => Some("log out"),
        "screensaver" => Some("lock the screen"),
        "sysrq" => Some("send a kernel system request"),
        "print" if linux && has("option") => Some("send a kernel system request"),
        "terminateserver" => Some("end the graphical session"),
        "backspace" if linux && has("ctrl") && has("option") => Some("end the graphical session"),
        k if k.starts_with("xf86switchvt") => Some("switch to a text console"),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12"
            if linux && has("ctrl") && has("option") =>
        {
            Some("switch to a text console")
        }
        "f4" if has("option") => Some("close the app"),
        "tab" if has("cmd") || (pc && has("option")) => Some("switch to another app"),
        "space" if has("cmd") => Some("open system search or switch the input source"),
        // Every spelling of Delete the drivers accept: `del` and the keypad's `KP_Delete` stay
        // as written after canonicalization.
        "delete" | "forward_delete" | "del" | "kpdelete" if has("ctrl") && has("option") => {
            Some("open system security controls")
        }
        "backspace" | "delete" | "forward_delete" | "del" | "kpdelete"
            if os == HostOs::MacOs && has("cmd") && has("shift") =>
        {
            Some("delete selected items")
        }
        "escape" if os == HostOs::Windows && (has("ctrl") || has("option")) => {
            Some("open the Start menu or switch to another app")
        }
        "q" if linux && has("ctrl") && !has("cmd") => Some("quit the app"),
        "l" if linux && has("ctrl") && has("option") => Some("lock the screen"),
        _ => None,
    }
}
