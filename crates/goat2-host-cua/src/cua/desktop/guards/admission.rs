//! Whether an input may be sent, alone or as part of a batch.

use serde_json::Value;

use super::{
    GuardInput, SendPolicy, chat_app_name, clipboard_paste_refusal, has_visible_click_bounds,
    is_copy_action, is_paste_action, is_paste_menu_item, open_file, resolve_key_press, send_policy,
    shortcuts,
};

#[derive(Debug, Clone, Default)]
pub struct Admission {
    pub refused: Option<crate::cua::screen_error::ScreenRunError>,
    pub clicked_table_cell: Option<Value>,
    pub clear_clicked_table_cell: bool,
    /// The admitted input copies or cuts: the dispatch settles clipboard ownership for the cell.
    pub copies_clipboard: bool,
    /// The admitted input pastes on the cell's clipboard ownership: the dispatch checks the
    /// clipboard again right before sending it.
    pub pastes_cell_clipboard: bool,
}

pub fn admit_desktop_input(input: &GuardInput<'_>) -> Admission {
    let mut admission = admit_desktop_input_checks(input);
    if admission.refused.is_none() {
        admission.copies_clipboard = is_copy_action(input.method, input.args, input.element);
        admission.pastes_cell_clipboard = input.strict == Some(true)
            && input.clipboard_owned_by_cell
            && (is_paste_menu_item(input.element)
                || is_paste_action(input.method, input.args, None, None));
    }
    admission
}

fn admit_desktop_input_checks(input: &GuardInput<'_>) -> Admission {
    use crate::cua::screen_error::fail;
    let refuse = |code, detail: &'static str, public_message: &'static str, message: String| {
        let mut error = fail(code, message);
        error.detail = Some(detail.to_owned());
        error.public_message = Some(public_message);
        Admission {
            refused: Some(error),
            ..Admission::default()
        }
    };
    let m = input.method;
    let a = input.args;
    let e = input.element;
    let token = input.element_token;
    let guard = input.strict == Some(true);
    if let Some(error) = shortcuts::refusal(m, a, input.bundle_id) {
        return Admission {
            refused: Some(error),
            ..Admission::default()
        };
    }
    if m == "open_file"
        && let Some(error) = open_file::admission(a, input.bundle_id)
    {
        return Admission {
            refused: Some(error),
            ..Admission::default()
        };
    }
    if m == "type_text" && a.get("replace") == Some(&Value::Bool(true)) {
        const MSG: &str = "Use setValue(target, text) to replace a field's whole value; type() inserts at the cursor.";
        return refuse("unsupported", "type_replace_unsupported", MSG, MSG.into());
    }
    let paste_refused = || Admission {
        refused: Some(clipboard_paste_refusal()),
        ..Admission::default()
    };
    // A drag onto a Paste menu item is never a cell-owned paste.
    if guard
        && ((is_paste_menu_item(e) && !input.clipboard_owned_by_cell)
            || input
                .drag_endpoints
                .as_ref()
                .is_some_and(|ends| ends.iter().any(|end| is_paste_menu_item(end.element))))
    {
        return paste_refused();
    }
    let bounds_error = |label: String| {
        format!(
            "Element {label} has no visible click bounds; scroll it into view (scroll({label})) or observe again."
        )
    };
    const BOUNDS_PUBLIC: &str =
        "Target element has no visible click bounds; scroll it into view or observe again.";
    if guard && let Some(ends) = &input.drag_endpoints {
        for end in ends {
            if let Some(t) = &end.element_token
                && !has_visible_click_bounds(end.placed, input.window_bounds, end.element)
            {
                return refuse(
                    "invalid_argument",
                    "no_visible_click_bounds",
                    BOUNDS_PUBLIC,
                    bounds_error(
                        end.element
                            .and_then(|e| e.index)
                            .map_or_else(|| t.clone(), |i| i.to_string()),
                    ),
                );
            }
        }
    }
    if guard && !input.clipboard_owned_by_cell && is_paste_action(m, a, None, None) {
        return paste_refused();
    }
    if guard
        && matches!(m, "click" | "right_click")
        && let Some(t) = token
        && !has_visible_click_bounds(input.placed, input.window_bounds, e)
    {
        return refuse(
            "invalid_argument",
            "no_visible_click_bounds",
            BOUNDS_PUBLIC,
            bounds_error(
                e.and_then(|e| e.index)
                    .map_or_else(|| t.to_owned(), |i| i.to_string()),
            ),
        );
    }
    let addressed = e.filter(|e| e.table_cell).and_then(|e| {
        e.index
            .map(|i| Value::from(i as u64))
            .or_else(|| token.map(Value::from))
    });
    let clicked = if token.is_none() {
        input.last_clicked_table_cell.cloned()
    } else {
        None
    };
    let key = matches!(m, "press_key" | "hotkey").then(|| resolve_key_press(a));
    let edits = key.as_ref().is_some_and(|(k, mods)| {
        matches!(k.as_str(), "backspace" | "delete" | "forward_delete")
            || (!mods.contains("cmd")
                && !mods.contains("ctrl")
                && (k == "tab" || (k.chars().count() == 1 && k != " ")))
    });
    let cell = if m == "type_text" || edits {
        addressed.as_ref().or(clicked.as_ref())
    } else if m == "set_value" {
        addressed.as_ref()
    } else {
        None
    };
    if guard && let Some(cell) = cell {
        let label = cell
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| cell.to_string());
        return refuse(
            "invalid_argument",
            "table_cell_not_editing",
            "Target is a name cell in a list or table that is not being edited; press Enter on it to start editing, observe() again, then type into the focused cell.",
            format!(
                "Element {label} is a name cell in a list or table that is not being edited, so typing or setValue would go to the list or rename the file. Press Enter on it to start editing, observe() again and type into the focused cell by its number; to go to a folder, open Go to Folder (cmd+shift+g) and set its PathTextField."
            ),
        );
    }
    if guard && let Some(chat) = chat_app_name(input.app_id, input.bundle_id) {
        let point = a.get("point").and_then(Value::as_object);
        let aimed = ["x", "y", "from_x", "from_y", "to_x", "to_y"]
            .iter()
            .any(|k| a.contains_key(*k) || point.is_some_and(|p| p.contains_key(*k)));
        match send_policy(m, a, token, e, aimed) {
            SendPolicy::Allow => (),
            SendPolicy::RefusePoint => {
                return refuse(
                    "invalid_argument",
                    "chat_point_refused",
                    if m == "drag" {
                        "Drag is unavailable in chat apps because a pointer gesture cannot be checked for a send button; click or scroll an observed element by number instead."
                    } else {
                        "Use observed element numbers in chat apps; pointer coordinates cannot be checked for a send button."
                    },
                    if m == "drag" {
                        format!(
                            "Drag is unavailable in {chat} because a pointer gesture cannot be checked for a send button; click or scroll an element by number instead."
                        )
                    } else {
                        format!(
                            "Use element numbers in {chat}; a point cannot be checked for a send button."
                        )
                    },
                );
            }
            SendPolicy::RefuseUnaddressed => {
                return refuse(
                    "invalid_argument",
                    "chat_unaddressed_refused",
                    "In chat apps, keys without a target go to whatever has focus, often the message field. Pass an observed target element.",
                    format!(
                        "In {chat}, keys without a target go to whatever has focus, often the message field. Name the field."
                    ),
                );
            }
            SendPolicy::RefuseSend => {
                return refuse(
                    "permission_denied",
                    "chat_send_requires_flag",
                    "This action can send a message in a chat app. Call it again with { send: true } if the person asked you to send it.",
                    format!(
                        "This can send a message in {chat}. If the person asked you to send it, call it again with {{ send: true }}; otherwise leave the text in the field and tell them it is ready."
                    ),
                );
            }
        }
    }
    if matches!(m, "click" | "right_click") && e.is_some_and(|e| e.table_cell) {
        return Admission {
            clicked_table_cell: Some(addressed.unwrap_or(Value::from(0))),
            ..Admission::default()
        };
    }
    if key
        .as_ref()
        .is_some_and(|(k, mods)| k == "enter" && mods.is_empty())
        && addressed.as_ref().or(clicked.as_ref()).is_some()
    {
        return Admission {
            clear_clicked_table_cell: true,
            ..Admission::default()
        };
    }
    if token.is_some()
        && !e.is_some_and(|e| e.table_cell)
        && matches!(
            m,
            "click" | "right_click" | "press_key" | "type_text" | "set_value"
        )
    {
        return Admission {
            clear_clicked_table_cell: true,
            ..Admission::default()
        };
    }
    Admission::default()
}

pub const BATCH_FAILED_CATEGORIES: [&str; 3] = ["partial", "suspected_noop", "refused"];

/// Preflight all calls before dispatch, retaining a simulated clicked cell.
pub fn preflight_desktop_batch<'a, T>(
    calls: &'a [T],
    mut inspect: impl FnMut(
        &'a T,
    ) -> Result<
        (u64, GuardInput<'a>),
        Box<crate::cua::screen_error::ScreenRunError>,
    >,
    call_id: impl Fn(&T) -> u64,
) -> Option<Vec<(u64, crate::cua::screen_error::ScreenRunError)>> {
    let mut simulated: Option<Value> = None;
    let mut initialized = false;
    for (index, call) in calls.iter().enumerate() {
        let result = inspect(call).and_then(|(_, input)| {
            if !initialized {
                simulated = input.last_clicked_table_cell.cloned();
                initialized = true;
            }
            let local = GuardInput {
                last_clicked_table_cell: simulated.as_ref(),
                ..input
            };
            let admission = admit_desktop_input(&local);
            if let Some(error) = admission.refused {
                return Err(Box::new(error));
            }
            if let Some(cell) = admission.clicked_table_cell {
                simulated = Some(cell);
            }
            Ok(())
        });
        if let Err(error) = result {
            let halted = call_id(call);
            return Some(calls.iter().enumerate().map(|(i, c)| (call_id(c), if i == index { (*error).clone() } else { crate::cua::screen_error::fail("not_run", format!("Call {halted} in this cell failed, so this call did not run. Observe in a new cell before acting again.")) })).collect());
        }
    }
    None
}
