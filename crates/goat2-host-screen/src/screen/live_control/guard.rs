//! Input guards and pause helpers for paired-person live-view control.

use goat2_contracts::{LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction};

use super::LiveViewControlError;

/// Rejects dangerous host/window/DevTools shortcuts before sending anything to the browser tab.
/// Checks `key`, `code`, and `key_code` so macOS Alt-composed glyphs (e.g. Cmd+Opt+I -> "ˆ") and
/// crafted `Unidentified` payloads cannot bypass the guard.
/// Modifier bits match GOAT 1 `serverBrowserStream.ts:206-209`: Alt=1, Ctrl=2, Meta=4, Shift=8.
pub fn is_forbidden_live_key(key: &str, code: &str, key_code: Option<u32>, modifiers: u8) -> bool {
    let lower = key.to_ascii_lowercase();
    let norm_code = code.to_ascii_lowercase();
    if lower == "f12" || norm_code == "f12" || key_code == Some(123) {
        return true;
    }
    let alt = (modifiers & 1) != 0;
    let ctrl = (modifiers & 2) != 0;
    let meta = (modifiers & 4) != 0;
    let shift = (modifiers & 8) != 0;
    if alt && (lower == "f4" || norm_code == "f4" || key_code == Some(115)) {
        return true;
    }
    if meta
        && (matches!(lower.as_str(), "q" | "w" | "n" | "h" | "m" | ",")
            || matches!(
                norm_code.as_str(),
                "keyq" | "keyw" | "keyn" | "keyh" | "keym" | "comma"
            )
            || matches!(key_code, Some(81 | 87 | 78 | 72 | 77 | 188)))
    {
        return true;
    }
    if (meta || ctrl)
        && (shift || alt)
        && (matches!(lower.as_str(), "i" | "j" | "c")
            || matches!(norm_code.as_str(), "keyi" | "keyj" | "keyc")
            || matches!(key_code, Some(73 | 74 | 67)))
    {
        return true;
    }
    false
}

/// Input that only lets go of something already held (a mouse button or key coming up). Allowed
/// while remote control is paused so a viewer's held button or key never stays stuck down.
pub(super) fn is_release_only_input(event: &LiveViewInputEvent) -> bool {
    matches!(
        event,
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            ..
        } | LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Up,
            ..
        }
    )
}

pub(super) fn paused_error() -> LiveViewControlError {
    LiveViewControlError::new(
        "live_view_paused",
        "The person at this machine paused remote control.",
    )
}
