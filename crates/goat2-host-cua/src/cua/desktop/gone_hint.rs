//! Port of DesktopGoneHint.ts at v1 916b5ccc1b2.
use super::bound::BoundWindow;
use super::windows::WindowEntry;
use crate::cua::js::utf16_len;
use crate::cua::screen_error::ScreenRunError;
use crate::screen::app_port::CandidateWindow;

/// Projects up to 8 alternate windows into structured [CandidateWindow] entries (`CUA-N1`).
pub fn candidate_windows_from(
    windows: &[WindowEntry],
    exclude_window_id: u64,
) -> Vec<CandidateWindow> {
    windows
        .iter()
        .filter(|window| window.window_id != exclude_window_id)
        .take(8)
        .map(|window| CandidateWindow {
            window_id: window.window_id,
            title: window.title.clone(),
        })
        .collect()
}

pub(super) fn closed_window_step(window_id: u64) -> String {
    format!("The bound window (window_id: {window_id}) is closed. Pick one from screen.discover().")
}

pub fn gone_hint(
    mut error: ScreenRunError,
    bound: &BoundWindow,
    windows: Option<&[WindowEntry]>,
) -> ScreenRunError {
    if error.detail.as_deref() != Some("window_gone") {
        return error;
    }
    error.next_step = closed_window_step(bound.window_id);
    if error.candidate_windows.is_empty()
        && let Some(list) = windows
    {
        error.candidate_windows = candidate_windows_from(list, bound.window_id);
    }
    let Some(bundle_id) = bound.bundle_id.as_ref() else {
        return error;
    };
    let windows: Vec<_> = windows
        .unwrap_or_default()
        .iter()
        .filter(|window| window.window_id != bound.window_id)
        .collect();
    if windows.is_empty() {
        return error;
    }
    let prefix = format!(
        "The bound window (window_id: {}) is closed. Windows seen open in this cell: ",
        bound.window_id
    );
    let mut choices = Vec::new();
    for window in &windows {
        let sheet = window
            .sheet_of
            .map(|id| format!(", sheet parent: {id}"))
            .unwrap_or_default();
        let process = if window.pid == bound.pid {
            String::new()
        } else {
            format!(", another process (pid {})", window.pid)
        };
        let choice = format!(
            "window_id: {}, title: {}{}{}: screen.app({{ bundle_id: {}, window_id: {} }})",
            window.window_id,
            serde_json::json!(window.title),
            sheet,
            process,
            serde_json::json!(bundle_id),
            window.window_id
        );
        let mut candidate = choices.clone();
        candidate.push(choice.clone());
        if utf16_len(&format!(
            "{prefix}{}. More windows: screen.discover().",
            candidate.join("; ")
        )) > 1024
        {
            break;
        }
        choices.push(choice);
    }
    if choices.is_empty() {
        return error;
    }
    error.next_step = format!(
        "{prefix}{}.{}",
        choices.join("; "),
        if choices.len() < windows.len() {
            " More windows: screen.discover()."
        } else {
            ""
        }
    );
    error
}
