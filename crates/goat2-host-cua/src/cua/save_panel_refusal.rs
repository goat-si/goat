//! The sub-reason a `save_panel_restricted` refusal carries (live field retro 20261211.1, slice
//! M1). The driver refuses Open/Save panel input only for some paths and names, and says which
//! rule fired: `dotfile_or_traversal`, `unreadable_panel_folder`, `executable_extension`, or a
//! later one. The host keeps that token as the refusal's `detail` (it used to overwrite it with
//! the code itself), so the agent can fix the name or path instead of abandoning the panel.
//!
//! Only a strict snake_case token crosses the screen boundary ([SafeRefusalCode]); driver prose,
//! paths and file names never do. A known token also picks its own static guidance.

use serde_json::{Map, Value};

use super::refusal_routing::{PassThroughGuidance, RecoveryAction, SafeRefusalCode};

/// The refusal code these sub-reasons belong to.
pub const SAVE_PANEL_RESTRICTED: &str = "save_panel_restricted";

/// Keys a driver may name the sub-reason with, nested under `refusal` first, then top level.
const SUB_REASON_KEYS: [&str; 4] = ["reason", "sub_reason", "subReason", "detail"];

fn is_save_panel_code(code: &str) -> bool {
    code.trim().eq_ignore_ascii_case(SAVE_PANEL_RESTRICTED)
}

/// The sub-reason token of a `save_panel_restricted` refusal, when `code` is that refusal and the
/// driver's payload names one that passes the [SafeRefusalCode] grammar. Anything else (prose, a
/// path, the code repeated) yields None.
pub fn save_panel_sub_reason(
    code: Option<&str>,
    structured: Option<&Map<String, Value>>,
) -> Option<SafeRefusalCode> {
    if !code.is_some_and(is_save_panel_code) {
        return None;
    }
    let structured = structured?;
    let nested = structured.get("refusal").and_then(Value::as_object);
    nested
        .into_iter()
        .chain(std::iter::once(structured))
        .flat_map(|map| SUB_REASON_KEYS.iter().filter_map(|key| map.get(*key)))
        .filter_map(Value::as_str)
        .filter(|raw| !is_save_panel_code(raw))
        .find_map(SafeRefusalCode::parse)
}

/// Static message and next step for a known sub-reason (the thrown form's text).
pub fn save_panel_sub_reason_text(sub_reason: &str) -> Option<(&'static str, &'static str)> {
    match sub_reason {
        "dotfile_or_traversal" => Some((
            "The Open/Save panel refused a name or path that starts with a dot or has a '..' segment; nothing was sent.",
            "Use a visible name and a plain absolute folder path without '..' (Go to Folder: cmd+shift+g); ask the person if a hidden file or folder is really needed.",
        )),
        "unreadable_panel_folder" => Some((
            "The Open/Save panel's current folder could not be read to check it; nothing was sent.",
            "Try Go to Folder (cmd+shift+g) once and observe. Some panels never show their folder, so if the same answer comes back, press Escape and ask the person to choose the file.",
        )),
        "unreadable_panel_selection" => Some((
            "Not every item selected in the Open panel could be read to check it; nothing was sent.",
            "Select fewer items or a single file, use Go to Folder (cmd+shift+g), or press Escape.",
        )),
        "unreadable_goto_path" => Some((
            "The path in Go to Folder could not be read to check it; nothing was sent.",
            "Set the PathTextField with setValue, observe that it shows the path, and press Return.",
        )),
        "protected_folder" => Some((
            "The Open/Save panel is in a folder that is protected from automated input; nothing was sent.",
            "Go to another folder with Go to Folder (cmd+shift+g), or press Escape and ask the person.",
        )),
        "panel_double_click" | "panel_right_click" | "panel_drag" => Some((
            "Double-clicks, right-clicks and drags are refused inside an Open/Save panel; nothing was sent.",
            "Click the item once and then the panel's own button, or use Go to Folder (cmd+shift+g).",
        )),
        "private_key_file" => Some((
            "The Open/Save panel refused a file that holds a private key; nothing was sent.",
            "Choose another file, or press Escape and ask the person to handle that file themselves.",
        )),
        "executable_extension" => Some((
            "The Open/Save panel refused a file name with an executable extension; nothing was sent.",
            "Use a document extension, or ask the person to save or open that executable file themselves.",
        )),
        _ => None,
    }
}

/// Tier 2 guidance for a known sub-reason; None keeps the generic save_panel_restricted text.
pub fn save_panel_sub_reason_guidance(sub_reason: &str) -> Option<PassThroughGuidance> {
    let (reason, next_step) = save_panel_sub_reason_text(sub_reason)?;
    Some(PassThroughGuidance {
        reason,
        next_step,
        next_call: Some("await app.observe()"),
        playbook: Some("xpc-sheets-dialogs"),
        recovery_action: RecoveryAction::UseDifferentTool,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sub(code: &str, payload: Value) -> Option<String> {
        save_panel_sub_reason(Some(code), payload.as_object()).map(SafeRefusalCode::into_string)
    }

    #[test]
    fn reads_the_sub_reason_nested_first_then_top_level() {
        assert_eq!(
            sub(
                "save_panel_restricted",
                json!({"refusal": {"code": "save_panel_restricted", "reason": "dotfile_or_traversal"}})
            )
            .as_deref(),
            Some("dotfile_or_traversal")
        );
        assert_eq!(
            sub(
                "SAVE_PANEL_RESTRICTED",
                json!({"code": "save_panel_restricted", "detail": "executable_extension"})
            )
            .as_deref(),
            Some("executable_extension")
        );
        assert_eq!(
            sub(
                "save_panel_restricted",
                json!({"code": "save_panel_restricted", "sub_reason": "unreadable_panel_folder"})
            )
            .as_deref(),
            Some("unreadable_panel_folder")
        );
        // A later driver's token still crosses, without guidance of its own.
        assert_eq!(
            sub("save_panel_restricted", json!({"reason": "future_rule"})).as_deref(),
            Some("future_rule")
        );
        assert!(save_panel_sub_reason_guidance("future_rule").is_none());
    }

    #[test]
    fn never_lets_prose_paths_or_other_codes_through() {
        for payload in [
            json!({"reason": "/Users/jun/.ssh/id_rsa"}),
            json!({"reason": "Name starts with a dot"}),
            json!({"reason": "save_panel_restricted"}),
            json!({"detail": "save_panel_restricted"}),
            json!({"reason": 42}),
            json!({}),
        ] {
            assert_eq!(
                sub("save_panel_restricted", payload.clone()),
                None,
                "{payload}"
            );
        }
        assert_eq!(
            sub("pointer_busy", json!({"reason": "dotfile_or_traversal"})),
            None
        );
        assert_eq!(save_panel_sub_reason(None, None), None);
    }

    #[test]
    fn known_sub_reasons_get_tier2_guidance_that_never_retries() {
        for known in [
            "dotfile_or_traversal",
            "unreadable_panel_folder",
            "executable_extension",
            "unreadable_panel_selection",
            "private_key_file",
            "unreadable_goto_path",
            "protected_folder",
            "panel_double_click",
            "panel_right_click",
            "panel_drag",
        ] {
            let guidance = save_panel_sub_reason_guidance(known).unwrap();
            assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
            assert_eq!(guidance.playbook, Some("xpc-sheets-dialogs"));
            assert!(guidance.reason.contains("nothing was sent"), "{known}");
            assert!(!guidance.reason.contains("macOS"), "{known}");
        }
    }
}
