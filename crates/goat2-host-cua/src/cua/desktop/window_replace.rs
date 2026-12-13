//! Ghost window (`ax_window_unresolved` / empty AX tree on `!is_on_screen`) detection and safe
//! read-only window replacement resolution (`CUA-N1`).
//!
//! Invariants:
//! - Mutations (`click`, `type`, `setValue`, `menu`, `press`, `drag`) NEVER call this module to
//!   retarget; they stay 100% fail-closed.
//! - `resolve_ghost_window` NEVER rebinds or evicts a handle while `bound.window_id` is still
//!   listed `is_on_screen: true`; rebind/eviction requires an authoritative closure signal
//!   (`!is_on_screen` or absent from `list_windows`).
//! - When `observe()` receives `ax_window_unresolved` while `bound.window_id` is transiently
//!   `is_on_screen: true` (AppKit's ~500ms `orderOut:` fade window), `should_poll_fading_ghost`
//!   guides a short bounded re-poll of `list_windows` (`GHOST_FADE_POLL_STEPS_MS`) so genuine
//!   closing animations reach authoritative closure without ever rebinding a still-live window.
//! - Read-only `observe()` on an implicit app bind (`!bound.explicit_window_id`) safely rebinds
//!   ONLY after authoritative closure when the same PID has exactly ONE unambiguous live on-screen
//!   replacement window (`layer == 0`, `width > 1`, `height > 1`).
//! - Explicit `windowId` binds or ambiguous multi-window replacements ALWAYS fail closed with
//!   `window_gone` and structured `candidateWindows`.

use serde_json::{Map, Value};

use super::bound::BoundWindow;
use super::gone_hint::candidate_windows_from;
use super::windows::{WindowEntry, is_live_app_window, sort_front_first};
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
    /// Implicit handle (`!explicit_window_id`), bound window is absent/`!is_on_screen` (or fading
    /// out with `ax_window_unresolved` + fade evidence), and the same PID has exactly one
    /// unambiguous live on-screen replacement window.
    Rebind {
        replacement: WindowEntry,
        windows: Vec<WindowEntry>,
    },
    /// Explicit `windowId` bind, ambiguous multi-window replacement, or dead/hidden window with
    /// no single replacement. Fail closed with `window_gone` + structured `candidateWindows`.
    WindowGone { candidates: Vec<WindowEntry> },
}

/// Filters `windows` to live on-screen non-sliver app windows (layer 0 or a modal panel)
/// belonging to `bound.pid` other than `bound.window_id`, front first, preferring non-sheet main
/// windows when any exist.
pub fn live_replacement_candidates(
    bound_pid: u64,
    exclude_window_id: u64,
    windows: &[WindowEntry],
) -> Vec<WindowEntry> {
    let all = on_screen_alternatives(bound_pid, exclude_window_id, windows);
    let main_only: Vec<WindowEntry> = all
        .iter()
        .filter(|w| !w.sheet && !w.goto_sheet)
        .cloned()
        .collect();
    if main_only.is_empty() { all } else { main_only }
}

/// Every other live on-screen app window of `bound_pid` (sheets and modal panels included), front
/// first: what a caller refused because its still-visible window is not key can bind instead.
pub fn on_screen_alternatives(
    bound_pid: u64,
    exclude_window_id: u64,
    windows: &[WindowEntry],
) -> Vec<WindowEntry> {
    let mut all: Vec<WindowEntry> = windows
        .iter()
        .filter(|w| w.window_id != exclude_window_id && w.pid == bound_pid && is_live_app_window(w))
        .cloned()
        .collect();
    sort_front_first(&mut all);
    all
}

/// Bounded backoff steps (600ms total) used by read-only `observe()` to re-poll `list_windows`
/// when `ax_window_unresolved` arrives while the bound window is still transiently `is_on_screen`
/// during AppKit's ~500ms `orderOut:` fade animation.
pub const GHOST_FADE_POLL_STEPS_MS: &[i64] = &[150, 200, 250];

/// Bounded fade window (ms) after a completed input during which an unobserved freshly bound
/// window returning `ax_window_unresolved` triggers the short ghost-fade poll (`v2.1 D11`).
pub const GHOST_FADE_RECENT_INPUT_WINDOW_MS: i64 = 2_000;

/// True when read-only `observe()` should briefly re-poll `list_windows` to wait for an
/// authoritative closure signal (`!is_on_screen` or absent) during AppKit's ~500ms `orderOut:`
/// fade window, while avoiding any sleep on untouched lone non-AX canvas windows.
pub fn should_poll_fading_ghost(
    bound: &BoundWindow,
    state: &Map<String, Value>,
    windows: Option<&[WindowEntry]>,
    now_ms: i64,
) -> bool {
    if !is_ax_window_unresolved(state) {
        return false;
    }
    let Some(list) = windows else {
        return false;
    };
    let Some(current) = list.iter().find(|w| w.window_id == bound.window_id) else {
        return false;
    };
    if !current.is_on_screen {
        return false;
    }
    let previously_had_ax = bound.last_tree.is_some()
        || bound.full_observation_id.is_some()
        || bound
            .elements_by_token
            .as_ref()
            .is_some_and(|elems| !elems.is_empty());
    let recently_mutated = bound
        .last_input_at
        .or(bound.input_driven_at)
        .is_some_and(|at| {
            (0..=GHOST_FADE_RECENT_INPUT_WINDOW_MS).contains(&now_ms.saturating_sub(at))
        });
    let is_transient_panel = current.panel_candidate || current.sheet || current.goto_sheet;
    let has_sibling = !live_replacement_candidates(bound.pid, bound.window_id, list).is_empty();
    previously_had_ax || recently_mutated || is_transient_panel || has_sibling
}

/// Resolves whether a ghost/empty read state should stay as-is, safely rebind (read-only implicit
/// single replacement), or fail closed with `window_gone`.
///
/// Always returns [GhostWindowResolution::NotGhost] while `bound.window_id` is still reported
/// `is_on_screen: true`; rebind and eviction require an authoritative closure signal.
pub fn resolve_ghost_window(
    bound: &BoundWindow,
    _state: &Map<String, Value>,
    windows: Option<&[WindowEntry]>,
    allow_window_replace: bool,
) -> GhostWindowResolution {
    let Some(list) = windows else {
        return GhostWindowResolution::NotGhost;
    };
    let current_on_screen = list
        .iter()
        .any(|w| w.window_id == bound.window_id && w.is_on_screen);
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
pub fn ghost_window_gone_error(bound: &BoundWindow, candidates: &[WindowEntry]) -> ScreenRunError {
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
            z_index: None,
            goto_sheet: false,
            sheet: false,
            panel_candidate: false,
            display_label: None,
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
        // A single live on-screen non-AX window (no sibling replacement) or transient list_windows None must not be evicted.
        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: non-ax",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        // Live on-screen non-AX window (no prior AX, not a panel/sheet, sibling already existed at
        // bind time) must NEVER silently rebind to its sibling or fail closed as WindowGone.
        let mut live_non_ax_implicit = sample_bound(false);
        live_non_ax_implicit.bound_windows = Some(windows.clone());
        assert!(matches!(
            resolve_ghost_window(&live_non_ax_implicit, &unresolved, Some(&windows), true),
            GhostWindowResolution::NotGhost
        ));
        let mut live_non_ax_explicit = sample_bound(true);
        live_non_ax_explicit.bound_windows = Some(windows.clone());
        assert!(matches!(
            resolve_ghost_window(&live_non_ax_explicit, &unresolved, Some(&windows), true),
            GhostWindowResolution::NotGhost
        ));
        let single_window = vec![win(7, "Canvas", true)];
        assert!(matches!(
            resolve_ghost_window(&bound, &unresolved, Some(&single_window), true),
            GhostWindowResolution::NotGhost
        ));
        assert!(matches!(
            resolve_ghost_window(&bound, &unresolved, None, true),
            GhostWindowResolution::NotGhost
        ));
    }

    #[test]
    fn on_screen_window_never_rebinds_or_evicts_without_authoritative_closure() {
        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: orderOut fade",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        // Even with prior AX observation, a transient panel flag, and a single sibling,
        // `resolve_ghost_window` stays NotGhost while window 7 is still reported is_on_screen: true.
        let mut implicit_prior_ax = sample_bound(false);
        implicit_prior_ax.full_observation_id = Some("obs_1".into());
        let mut panel_win = win(7, "Open", true);
        panel_win.panel_candidate = true;
        let on_screen_windows = vec![panel_win, win(99, "Untitled", true)];
        assert!(should_poll_fading_ghost(
            &implicit_prior_ax,
            &unresolved,
            Some(&on_screen_windows),
            10_000,
        ));
        assert!(matches!(
            resolve_ghost_window(
                &implicit_prior_ax,
                &unresolved,
                Some(&on_screen_windows),
                true
            ),
            GhostWindowResolution::NotGhost
        ));
        let mut explicit_prior_ax = sample_bound(true);
        explicit_prior_ax.full_observation_id = Some("obs_1".into());
        assert!(matches!(
            resolve_ghost_window(
                &explicit_prior_ax,
                &unresolved,
                Some(&on_screen_windows),
                true
            ),
            GhostWindowResolution::NotGhost
        ));
        // Once authoritative closure arrives (!is_on_screen or absent), polling stops and
        // implicit single replacement rebinds while explicit/ambiguous fail closed.
        let closed_windows = vec![win(7, "Open", false), win(99, "Untitled", true)];
        assert!(!should_poll_fading_ghost(
            &implicit_prior_ax,
            &unresolved,
            Some(&closed_windows),
            10_000,
        ));
        assert!(matches!(
            resolve_ghost_window(&implicit_prior_ax, &unresolved, Some(&closed_windows), true),
            GhostWindowResolution::Rebind { ref replacement, .. } if replacement.window_id == 99
        ));
        assert!(matches!(
            resolve_ghost_window(&explicit_prior_ax, &unresolved, Some(&closed_windows), true),
            GhostWindowResolution::WindowGone { ref candidates } if candidates.len() == 1 && candidates[0].window_id == 99
        ));
        // Lone non-AX canvas window with no prior AX, no panel flag, and no sibling does not poll.
        let single_canvas = vec![win(7, "Canvas", true)];
        assert!(!should_poll_fading_ghost(
            &sample_bound(false),
            &unresolved,
            Some(&single_canvas),
            10_000,
        ));
    }

    #[test]
    fn should_poll_fading_ghost_true_for_unobserved_recently_mutated_sole_window() {
        let unresolved = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: orderOut fade",
            "tree_markdown": "",
            "elements": []
        })
        .as_object()
        .unwrap()
        .clone();
        let single_window = vec![win(7, "Untitled", true)];

        // Untouched sole non-AX canvas stays false (0ms overhead).
        assert!(!should_poll_fading_ghost(
            &sample_bound(false),
            &unresolved,
            Some(&single_window),
            10_000,
        ));

        // Unobserved freshly bound sole window mutated within the 2,000ms fade window polls.
        let mut mutated = sample_bound(false);
        mutated.last_input_at = Some(8_500);
        assert!(should_poll_fading_ghost(
            &mutated,
            &unresolved,
            Some(&single_window),
            10_000,
        ));
        assert!(should_poll_fading_ghost(
            &mutated,
            &unresolved,
            Some(&single_window),
            10_500,
        ));

        // Mutation older than 2,000ms does not poll (preserves 0ms overhead on live canvas).
        assert!(!should_poll_fading_ghost(
            &mutated,
            &unresolved,
            Some(&single_window),
            10_501,
        ));
        // Clock skew where `input_driven_at > now_ms` fails closed to no poll.
        assert!(!should_poll_fading_ghost(
            &mutated,
            &unresolved,
            Some(&single_window),
            8_499,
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
