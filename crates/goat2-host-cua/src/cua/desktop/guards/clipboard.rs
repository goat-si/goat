//! Which inputs copy, cut or paste, by label, key and menu path.

use serde_json::{Map, Value};

use super::{DragEndpointGuard, GuardElement, bare_role, resolve_key_press};

/// A menu title or label in one canonical spelling: composed characters, and no spaces, control or invisible
/// format characters around it. Accessibility treats a decomposed title as the composed one, so the rules
/// below must see them as one too.
pub fn menu_title(label: &str) -> String {
    use unicode_general_category::{GeneralCategory, get_general_category};
    use unicode_normalization::UnicodeNormalization;
    let composed: String = label.nfc().collect();
    composed
        .trim_matches(|c: char| {
            crate::cua::js::is_js_space(c)
                || c.is_whitespace()
                || c.is_control()
                || get_general_category(c) == GeneralCategory::Format
        })
        .to_owned()
}

pub fn is_paste_label(label: &str) -> bool {
    [
        "paste",
        "paste and match style",
        "paste special…",
        "paste special...",
        "paste style",
        "붙여넣기",
        "스타일 붙여넣기",
    ]
    .contains(&menu_title(label).to_lowercase().as_str())
}

pub fn is_paste_menu_item(element: Option<&GuardElement>) -> bool {
    element.is_some_and(|e| {
        bare_role(&e.role) == "menuitem"
            && (is_paste_label(&e.name) || is_paste_label(&e.raw_label))
    })
}

pub fn is_copy_label(label: &str) -> bool {
    let lower = menu_title(label).to_lowercase();
    ["copy", "cut", "복사", "복사하기", "오려두기", "잘라내기"].contains(&lower.as_str())
        || is_item_copy_label(&lower)
}

/// A text in quotes, as Finder names one selected item: "x", “x” or ‘x’.
fn is_quoted_name(text: &str) -> bool {
    [
        ('"', '"'),
        ('\u{201c}', '\u{201d}'),
        ('\u{2018}', '\u{2019}'),
    ]
    .iter()
    .any(|(open, close)| {
        text.strip_prefix(*open)
            .and_then(|rest| rest.strip_suffix(*close))
            .is_some_and(|name| !name.trim().is_empty())
    })
}

fn is_count(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

/// Finder's Edit menu copy of the selected items (live field retro 20261211.1): "Copy 3 Items",
/// "Copy \"name\"" with straight or curly quotes, and the Korean "“name” 복사하기" or "항목 3개 복사하기"
/// forms. It writes the clipboard exactly like Copy, so it makes the cell the owner; lookalikes
/// such as "Copy Style" or "Copy \"x\" as Pathname" stay out. `lower` is trimmed and lowercased.
fn is_item_copy_label(lower: &str) -> bool {
    if let Some(rest) = lower.strip_prefix("copy ") {
        let rest = rest.trim();
        let counted = rest
            .strip_suffix(" items")
            .or_else(|| rest.strip_suffix(" item"))
            .is_some_and(is_count);
        return counted || is_quoted_name(rest);
    }
    let Some(head) = lower
        .strip_suffix("복사하기")
        .or_else(|| lower.strip_suffix("복사"))
    else {
        return false;
    };
    let head = head.trim();
    is_quoted_name(head)
        || head
            .strip_prefix("항목 ")
            .and_then(|n| n.strip_suffix('개'))
            .is_some_and(is_count)
        || head
            .strip_suffix(" 항목")
            .and_then(|n| n.strip_suffix('개'))
            .is_some_and(is_count)
}

pub fn is_copy_menu_item(element: Option<&GuardElement>) -> bool {
    element.is_some_and(|e| {
        bare_role(&e.role) == "menuitem" && (is_copy_label(&e.name) || is_copy_label(&e.raw_label))
    })
}

/// A copy or cut the cell sends: exactly cmd+c/x, ctrl+c/x, ctrl+shift+c/x, ctrl+insert or
/// shift+delete, a click (or Enter/Space) on the Copy or Cut menu item, or an invoke_menu path
/// ending in Copy or Cut. Its clipboard write is what makes the cell the clipboard's owner (see
/// clipboard_owner), so other chords never count.
pub fn is_copy_action(
    method: &str,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
) -> bool {
    if method == "click" && is_copy_menu_item(element) {
        return true;
    }
    if method == "press_key" || method == "hotkey" {
        let (key, modifiers) = resolve_key_press(args);
        let exactly = |set: &[&str]| {
            modifiers.len() == set.len() && set.iter().all(|m| modifiers.contains(*m))
        };
        if is_copy_menu_item(element)
            && exactly(&[])
            && matches!(key.as_str(), "enter" | "return" | "space")
        {
            return true;
        }
        if ((key == "c" || key == "x")
            && (exactly(&["cmd"]) || exactly(&["ctrl"]) || exactly(&["ctrl", "shift"])))
            || (key == "insert" && exactly(&["ctrl"]))
            || ((key == "delete" || key == "forward_delete") && exactly(&["shift"]))
        {
            return true;
        }
    }
    method == "invoke_menu"
        && args
            .get("path")
            .and_then(Value::as_array)
            .and_then(|path| path.last())
            .and_then(Value::as_str)
            .is_some_and(is_copy_label)
}

/// The refusal every paste gets unless the cell owns the clipboard.
pub fn clipboard_paste_refusal() -> crate::cua::screen_error::ScreenRunError {
    const PASTE_MSG: &str = "Paste would insert the person's clipboard. Insert text with type(text, N); it restores the clipboard.";
    let mut error = crate::cua::screen_error::fail("permission_denied", PASTE_MSG);
    error.detail = Some("clipboard_paste_blocked".to_owned());
    error.public_message = Some(PASTE_MSG);
    error
}

/// v1 paste checks, in admission order; callers apply these only in strict mode.
pub fn is_paste_action(
    method: &str,
    args: &Map<String, Value>,
    element: Option<&GuardElement>,
    endpoints: Option<&[DragEndpointGuard<'_>]>,
) -> bool {
    if is_paste_menu_item(element)
        || endpoints.is_some_and(|ends| ends.iter().any(|e| is_paste_menu_item(e.element)))
    {
        return true;
    }
    if method == "press_key" || method == "hotkey" {
        let (key, modifiers) = resolve_key_press(args);
        // Guard macOS (`cmd+v`) AND Windows/Linux (`ctrl+v`, `shift+insert`) paste chords (WL-406).
        if (key == "v" && (modifiers.contains("cmd") || modifiers.contains("ctrl")))
            || (key == "insert" && modifiers.contains("shift"))
        {
            return true;
        }
    }
    method == "invoke_menu"
        && args
            .get("path")
            .and_then(Value::as_array)
            .and_then(|path| path.last())
            .and_then(Value::as_str)
            .is_some_and(is_paste_label)
}
