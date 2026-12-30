//! Port of v1 apps/server/src/screenCode/DesktopInputGuards.ts @ 916b5ccc1b2.
//! Observation, key resolution, input admission and batch preflight.

use crate::cua::js::js_trim;

mod admission;
mod clipboard;
mod elements;
mod input;
mod keys;
pub(crate) mod open_file;
mod send;
pub(crate) mod shortcuts;

pub use admission::{
    Admission, BATCH_FAILED_CATEGORIES, admit_desktop_input, preflight_desktop_batch,
};
pub use clipboard::{
    clipboard_paste_refusal, is_copy_action, is_copy_label, is_copy_menu_item, is_paste_action,
    is_paste_label, is_paste_menu_item, menu_title,
};
pub use elements::{GuardElement, inspect_tree_elements};
pub use input::{
    DragEndpointGuard, GuardBound, GuardInput, GuardInputError, build_guard_input,
    has_visible_click_bounds,
};
pub(crate) use keys::names_cmd_key;
pub use keys::resolve_key_press;
pub use send::{SendPolicy, chat_app_name, send_policy};

pub fn bare_role(role: &str) -> String {
    let lower = js_trim(role).to_lowercase();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
}

/// Agent-facing outcome sentence for refusals, unknown outcomes and human pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    Refused,
    UnknownOutcome,
    PausedUnsent,
    PausedDispatched,
}

pub fn outcome_sentence(kind: OutcomeKind, app: Option<&str>) -> String {
    let target = app
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("the app");
    match kind {
        OutcomeKind::Refused => "Nothing was sent.".to_owned(),
        OutcomeKind::UnknownOutcome => {
            "It may have taken effect; get the state before retrying, and do not resend.".to_owned()
        }
        OutcomeKind::PausedUnsent => {
            format!("The person worked in {target} and GOAT paused, so nothing was sent.")
        }
        OutcomeKind::PausedDispatched => format!(
            "The person worked in {target} and GOAT paused. It may have taken effect; get the state before retrying, and do not resend."
        ),
    }
}

#[cfg(test)]
mod outcome_tests;

#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod shortcut_shim_tests;
