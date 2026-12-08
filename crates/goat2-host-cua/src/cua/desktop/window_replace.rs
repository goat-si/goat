//! Ghost window (`ax_window_unresolved` / empty AX tree on `!is_on_screen`) detection and safe
//! read-only window replacement resolution (`CUA-N1`).
//!
//! Invariants:
//! - Mutations (`click`, `type`, `setValue`, `menu`, `press`, `drag`) NEVER call this module to
//!   retarget; they stay 100% fail-closed.
//! - Read-only `observe()` on an implicit app bind (`!bound.explicit_window_id`) may safely rebind
//!   ONLY when the bound window is absent or off-screen (`!is_on_screen`) and the same PID has
//!   exactly ONE unambiguous live on-screen replacement window (`layer == 0`, `width > 1`,
//!   `height > 1`).
//! - Explicit `windowId` binds or ambiguous multi-window replacements ALWAYS fail closed with
//!   `window_gone` and structured `candidateWindows`.

use serde_json::{Map, Value};

use super::bound::BoundWindow;
use super::gone_hint::candidate_windows_from;
use super::windows::WindowEntry;
use crate::cua::screen_error::{ScreenRunError, fail};

/// Structured metadata returned in read-only `observe()` when an implicit handle safely rebinds
/// from a closed/hidden ghost window (e.g. AppKit `NSOpenPanel` `orderOut:`) to a single live
/// replacement window on the same PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowReplacedNotice {
    pub from_window_id: u64,
    pub to_window_id: u64,
    pub title: String,
}

impl WindowReplacedNotice {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "fromWindowId": self.from_window_id,
            "toWindowId": self.to_window_id,
            "title": self.title,
        })
    }

    pub fn warning_text(&self) -> String {
        format!(
            "Window {} closed/hidden; rebound read-only handle to {:?} ({}).",
            self.from_window_id, self.title, self.to_window_id
        )
    }
}

/// True when the driver replied with `degraded_reason: "ax_window_unresolved..."`.
pub fn is_ax_window_unresolved(state: &Map<String, Value>) -> bool {
    state.get("degraded") == Some(&Value::Bool(true))
        && state
            .get("degraded_reason")
            .and_then(Value::as_str)
            .is_some_and(|r| r.starts_with("ax_window_unresolved"))
}

/// True when a read-only `observe()` reply looks like a ghost window (either explicit
/// `ax_window_unresolved` degradation or an unfiltered empty tree with zero elements).
pub fn is_ghost_empty_state(state: &Map<String, Value>, filtered: bool, has_query: bool) -> bool {
    if is_ax_window_unresolved(state) {
        return true;
    }
    if filtered || has_query {
        return false;
    }
    let empty_elements = state
        .get("elements")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    let empty_tree = state
        .get("tree_markdown")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .is_empty();
    empty_elements && empty_tree
}

/// Outcome of probing `list_windows(bound.pid)` for a suspected ghost window.
#[derive(Debug, Clone)]
pub enum GhostWindowResolution {
    /// Bound window is still on-screen and did not report `ax_window_unresolved` (e.g. a live
    /// canvas/WebGL window with an empty AX tree). Keep existing behavior.
    NotGhost,
    /// Implicit handle (`!explicit_window_id`), bound window is absent/`!is_on_screen`, and the
    /// same PID has exactly one unambiguous live on-screen replacement window.
    Rebind {
        replacement: WindowEntry,
        windows: Vec<WindowEntry>,
    },
    /// Explicit `windowId` bind, ambiguous multi-window replacement, or dead/hidden window with
    /// no single replacement. Fail closed with `window_gone` + structured `candidateWindows`.
    WindowGone { candidates: Vec<WindowEntry> },
}

/// Filters `windows` to live on-screen layer-0 non-sliver windows belonging to `bound.pid` other
/// than `bound.window_id`, preferring non-sheet main windows when any exist.
pub fn live_replacement_candidates(
    bound_pid: u64,
    exclude_window_id: u64,
    windows: &[WindowEntry],
) -> Vec<WindowEntry> {
    let all: Vec<WindowEntry> = windows
        .iter()
        .filter(|w| {
            w.window_id != exclude_window_id
                && w.pid == bound_pid
                && w.is_on_screen
                && w.layer.unwrap_or(0) == 0
                && w.width.unwrap_or(2.0) > 1.0
                && w.height.unwrap_or(2.0) > 1.0
        })
        .cloned()
        .collect();
    let main_only: Vec<WindowEntry> = all
        .iter()
        .filter(|w| !w.sheet && !w.goto_sheet)
        .cloned()
        .collect();
    if main_only.is_empty() { all } else { main_only }
}

/// Resolves whether a ghost/empty read state should stay as-is, safely rebind (read-only implicit
/// single replacement), or fail closed with `window_gone`.
pub fn resolve_ghost_window(
    bound: &BoundWindow,
    _state: &Map<String, Value>,
    windows: Option<&[WindowEntry]>,
    allow_window_replace: bool,
) -> GhostWindowResolution {
    let Some(list) = windows else {
        return GhostWindowResolution::NotGhost;
    };
    let current = list.iter().find(|w| w.window_id == bound.window_id);
    let current_on_screen = current.is_some_and(|w| w.is_on_screen);
    if current_on_screen {
        return GhostWindowResolution::NotGhost;
    }
    let candidates = live_replacement_candidates(bound.pid, bound.window_id, list);
    if allow_window_replace && !bound.explicit_window_id && candidates.len() == 1 {
        return GhostWindowResolution::Rebind {
            replacement: candidates[0].clone(),
            windows: list.to_vec(),
        };
    }
    GhostWindowResolution::WindowGone { candidates }
}

/// Builds a fail-closed `window_gone` [ScreenRunError] carrying structured `candidate_windows`
/// and human/agent-readable `gone_hint` guidance.
pub fn ghost_window_gone_error(
    bound: &BoundWindow,
    candidates: &[WindowEntry],
) -> ScreenRunError {
    let mut err = fail(
        "target_missing",
        "That window is closed; pick one from screen.discover().",
    );
    err.detail = Some("window_gone".into());
    err.candidate_windows = candidate_windows_from(candidates, bound.window_id);
    super::gone_hint::gone_hint(err, bound, Some(candidates))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_bound(explicit_window_id: bool) -> BoundWindow {
        let mut bound = BoundWindow::new(
            json!({"kind": "app", "id": "target_1", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );
        bound.explicit_window_id = explicit_window_id;
        bound
    }

    fn win(window_id: u64, title: &str, is_on_screen: bool) -> WindowEntry {
        WindowEntry {
            window_id,
            pid: 42,
            title: title.into(),
            width: Some(600.0),
            height: Some(400.0),
            bounds: None,
            sheet_of: None,
            is_on_screen,
            on_current_space: Some(Some(true)),
            layer: Some(0),
            goto_sheet: false,
            sheet: false,
            panel_candidate: false,
        }
    }

    #[test]
    fn live_on_screen_empty_canvas_window_is_not_falsely_treated_as_ghost() {
        let bound = sample_bound(false);
        let empty_state = json!({"tree_markdown": "", "elements": []})
            .as_object()
            .unwrap()
            .clone();
        assert!(is_ghost_empty_state(&empty_state, false, false));
        let windows = vec![win(7, "Canvas", true), win(99, "Other", true)];
        assert!(matches!(
            resolve_ghost_window(&bound, &empty_state, Some(&windows), true),
            GhostWindowResolution::NotGhost
        ));
        // Even with ax_window_unresolved, a live on-screen window or transient list_windows None must not be evicted.
        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: non-ax",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        assert!(matches!(
            resolve_ghost_window(&bound, &unresolved, Some(&windows), true),
            GhostWindowResolution::NotGhost
        ));
        assert!(matches!(
            resolve_ghost_window(&bound, &unresolved, None, true),
            GhostWindowResolution::NotGhost
        ));
    }

    #[test]
    fn no_window_replace_forces_fail_closed_even_on_single_live_replacement() {
        let bound = sample_bound(false);
        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: gone",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        let windows = vec![win(7, "Open", false), win(99, "Untitled", true)];
        assert!(matches!(
            resolve_ghost_window(&bound, &unresolved, Some(&windows), false),
            GhostWindowResolution::WindowGone { ref candidates } if candidates.len() == 1 && candidates[0].window_id == 99
        ));
    }

    #[test]
    fn filtered_or_queried_empty_read_is_not_treated_as_ghost_unless_ax_unresolved() {
        let empty_state = json!({"tree_markdown": "", "elements": []})
            .as_object()
            .unwrap()
            .clone();
        assert!(!is_ghost_empty_state(&empty_state, true, false));
        assert!(!is_ghost_empty_state(&empty_state, false, true));

        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: gone",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        assert!(is_ghost_empty_state(&unresolved, true, true));
    }
}
