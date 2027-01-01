//! The driver probes CoreGraphics, Win32/DWM or the Linux compositor and fails closed. The host
//! enforces baseline target guards and evaluates supplied stacks without exposing peer titles,
//! bundle IDs or foreign PIDs.

use super::frames::Rect;
use crate::cua::manifest::{
    SCRIPT_RUNNER_EXCLUDED_DETAIL, SCRIPT_RUNNER_EXCLUDED_MESSAGE,
    SCRIPT_RUNNER_EXCLUDED_NEXT_STEP, is_excluded_application, is_script_runner_bundle,
    is_sensitive_application,
};
use crate::cua::private_mode::is_private_browsing_title;
use serde_json::{Map, Value, json};

/// Delivery modality of a desktop action, governing how live window-stack checks apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryMode {
    /// Background AX ignores ordinary occlusion. Secure input, exclusions, private surfaces and
    /// elevated security prompts still block delivery.
    BackgroundElement,
    /// Coordinate or foreground HID delivery requires every target point clear in live z-order.
    /// Ignore only identified non-interactive GOAT cursor overlays.
    CoordinateOrForeground,
    /// Typing and key presses check secure input, exclusions and private surfaces on the target
    /// and frontmost windows.
    Keyboard,
}

/// One live on-screen window in front-to-back stacking order (`z_order = 0` is frontmost).
#[derive(Clone, PartialEq)]
pub struct LiveWindowRecord {
    pub window_id: u64,
    pub pid: u32,
    pub bundle_id: Option<String>,
    /// Internal-only title used solely for private-browsing classification; NEVER emitted in
    /// errors, logs, or `Debug` output.
    pub title: Option<String>,
    /// Without title access (e.g. macOS Screen Recording), a missing browser title leaves
    /// privacy unknown.
    pub title_readable: bool,
    pub bounds: Rect,
    pub layer: i32,
    pub z_order: usize,
    pub is_on_screen: bool,
    pub alpha: f64,
    pub is_host_owned: bool,
    /// Only GOAT's non-interactive cursor overlay qualifies, never the desktop app.
    pub is_goat_overlay: bool,
}

impl std::fmt::Debug for LiveWindowRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveWindowRecord")
            .field("window_id", &self.window_id)
            .field("pid", &"[REDACTED]")
            .field("bundle_id", &self.bundle_id.as_ref().map(|_| "[REDACTED]"))
            .field("title", &self.title.as_ref().map(|_| "[REDACTED]"))
            .field("title_readable", &self.title_readable)
            .field("layer", &self.layer)
            .field("z_order", &self.z_order)
            .field("is_on_screen", &self.is_on_screen)
            .field("is_host_owned", &self.is_host_owned)
            .field("is_goat_overlay", &self.is_goat_overlay)
            .finish()
    }
}

/// Target window metadata evaluated against the live window stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowStackTarget {
    pub pid: u32,
    pub window_id: u64,
    pub bundle_id: Option<String>,
    pub private_mode_enabled: bool,
    pub secure_input_active: bool,
    /// A TCC-authorized helper can verify private titles at dispatch even when the host lacks
    /// Screen Recording.
    pub helper_verifies_private_titles: bool,
    /// Skip only the cursor helper's overlay, keeping interactive GOAT windows in scope.
    pub overlay_pid: Option<u32>,
    /// Off-screen AX delivery requires OS confirmation that the target PID is alive.
    pub target_pid_alive: bool,
}

/// Strictly redacted metadata for an occluding or blocking peer/excluded window.
/// Never carries peer window titles, bundle IDs, owner names, or foreign PIDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedWindowSummary {
    pub title: &'static str,
    pub is_excluded_or_private: bool,
    pub layer: i32,
    pub same_pid: bool,
}

impl RedactedWindowSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "title": self.title,
            "isExcludedOrPrivate": self.is_excluded_or_private,
            "layer": self.layer,
            "samePid": self.same_pid,
        })
    }
}

/// Fail-closed refusal produced by [`check_desktop_target_safe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopTargetUnsafeRefusal {
    pub code: &'static str,
    pub detail: &'static str,
    pub message: &'static str,
    pub next_step: &'static str,
    pub redacted_occluder: Option<RedactedWindowSummary>,
}

/// Outcome of [`check_desktop_target_safe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopTargetSafetyOutcome {
    Safe,
    Unsafe(DesktopTargetUnsafeRefusal),
}

impl DesktopTargetSafetyOutcome {
    pub fn is_safe(&self) -> bool {
        matches!(self, Self::Safe)
    }
}

/// Result returned by a [`LiveWindowStackProbe`].
#[derive(Debug, Clone, PartialEq)]
pub enum WindowStackProbeResult {
    /// Live front-to-back window stack captured from public OS window-server APIs.
    Live(Vec<LiveWindowRecord>),
    /// Platform (e.g. Linux Wayland) exposes no public global foreign window stack API; host
    /// enforces target-level privacy/exclusion/secure-input guards while driver owns occlusion.
    PlatformDriverOwned,
    /// Live OS probe failed (e.g. null `CGWindowListCopyWindowInfo`): fail closed.
    ProbeFailed,
    /// Strictly `#[cfg(test)]`-only passthrough for fake-driver unit tests that synthesize
    /// non-existent PIDs/windows without injecting a custom stack.
    #[cfg(test)]
    TestPassthrough,
}

/// Injectable live window-stack probe (public OS APIs in production, deterministic fixtures in tests).
pub trait LiveWindowStackProbe: Send + Sync {
    fn snapshot(&self) -> WindowStackProbeResult;
}

/// Known browser bundle prefixes/IDs whose window titles indicate private browsing mode.
pub fn is_browser_bundle(bundle_id: Option<&str>) -> bool {
    let Some(raw) = bundle_id else {
        return false;
    };
    let lower = raw.trim().to_ascii_lowercase();
    [
        "com.apple.safari",
        "com.google.chrome",
        "org.chromium.chromium",
        "com.brave.browser",
        "com.microsoft.edgemac",
        "org.mozilla.firefox",
        "company.thebrowser.browser",
        "app.zen-browser.zen",
        "com.vivaldi.vivaldi",
        "com.operasoftware.opera",
        "msedge",
        "chrome",
        "firefox",
        "brave",
        "chromium",
    ]
    .iter()
    .any(|prefix| lower == *prefix || lower.starts_with(&format!("{prefix}.")))
}

fn rect_contains_point(rect: Rect, px: f64, py: f64) -> bool {
    rect.w.is_finite()
        && rect.h.is_finite()
        && rect.x.is_finite()
        && rect.y.is_finite()
        && rect.w > 0.0
        && rect.h > 0.0
        && px >= rect.x
        && px <= rect.x + rect.w
        && py >= rect.y
        && py <= rect.y + rect.h
}

fn rect_center(rect: Rect) -> Option<(f64, f64)> {
    if rect.x.is_finite()
        && rect.y.is_finite()
        && rect.w.is_finite()
        && rect.h.is_finite()
        && rect.w > 0.0
        && rect.h > 0.0
    {
        Some((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
    } else {
        None
    }
}

/// Whether the target app's own window is off limits. Other apps' windows use [is_excluded_window],
/// so input meant for the target never lands in a password manager that computer use may control.
fn is_blocked_target_window(win: &LiveWindowRecord) -> bool {
    win.is_host_owned
        || win
            .bundle_id
            .as_deref()
            .is_some_and(is_excluded_application)
}

fn is_excluded_window(win: &LiveWindowRecord) -> bool {
    win.is_host_owned
        || win
            .bundle_id
            .as_deref()
            .is_some_and(is_sensitive_application)
}

fn is_private_window(win: &LiveWindowRecord, private_mode_enabled: bool) -> bool {
    private_mode_enabled
        && win
            .title
            .as_deref()
            .is_some_and(|t| is_private_browsing_title(t, win.bundle_id.as_deref()))
}

fn is_unreadable_private_browser_with_fallback(
    win: &LiveWindowRecord,
    fallback_bundle_id: Option<&str>,
    private_mode_enabled: bool,
    helper_verifies_private_titles: bool,
) -> bool {
    private_mode_enabled
        && !helper_verifies_private_titles
        && !win.title_readable
        && is_browser_bundle(win.bundle_id.as_deref().or(fallback_bundle_id))
}

fn is_unreadable_private_browser(
    win: &LiveWindowRecord,
    private_mode_enabled: bool,
    helper_verifies_private_titles: bool,
) -> bool {
    is_unreadable_private_browser_with_fallback(
        win,
        None,
        private_mode_enabled,
        helper_verifies_private_titles,
    )
}

/// Redacts peer or excluded window metadata so no foreign title, bundle ID, or PID leaks.
pub fn redact_peer_window_metadata(
    window: &LiveWindowRecord,
    target_pid: u32,
    private_mode_enabled: bool,
) -> RedactedWindowSummary {
    let is_excluded_or_private =
        is_excluded_window(window) || is_private_window(window, private_mode_enabled);
    RedactedWindowSummary {
        title: "[REDACTED]",
        is_excluded_or_private,
        layer: window.layer,
        same_pid: window.pid == target_pid,
    }
}

/// Fail closed on target guards even when the driver owns occlusion (e.g. Wayland).
pub fn check_target_baseline_safe(target: &WindowStackTarget) -> DesktopTargetSafetyOutcome {
    if target.secure_input_active {
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "secure_input",
            detail: "secure_input_active",
            message: "Secure input is active; desktop input was refused before dispatch.",
            next_step: "Ask the person to complete password or secure input first, then observe and retry.",
            redacted_occluder: None,
        });
    }
    if target
        .bundle_id
        .as_deref()
        .is_some_and(is_excluded_application)
    {
        if target
            .bundle_id
            .as_deref()
            .is_some_and(is_script_runner_bundle)
        {
            return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                code: "app_excluded",
                detail: SCRIPT_RUNNER_EXCLUDED_DETAIL,
                message: SCRIPT_RUNNER_EXCLUDED_MESSAGE,
                next_step: SCRIPT_RUNNER_EXCLUDED_NEXT_STEP,
                redacted_occluder: None,
            });
        }
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "app_excluded",
            detail: "target_app_excluded",
            message: "This application is excluded from desktop automation by safety policy.",
            next_step: "Target an approved non-excluded application window instead.",
            redacted_occluder: None,
        });
    }
    DesktopTargetSafetyOutcome::Safe
}

/// Check visibility, occlusion, exclusion, host ownership, secure input and private browsing.
/// Redact peer metadata on refusal.
pub fn check_desktop_target_safe(
    target: &WindowStackTarget,
    delivery_mode: DeliveryMode,
    live_windows: &[LiveWindowRecord],
    screen_points: &[(f64, f64)],
    overlay_window_ids: &[u64],
) -> DesktopTargetSafetyOutcome {
    if let DesktopTargetSafetyOutcome::Unsafe(refusal) = check_target_baseline_safe(target) {
        return DesktopTargetSafetyOutcome::Unsafe(refusal);
    }
    if live_windows.is_empty() {
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "window_stack_unverified",
            detail: "live_window_stack_empty",
            message: "Live window stack could not be verified; desktop input was refused before dispatch.",
            next_step: "Observe the window again and verify Desktop access before retrying.",
            redacted_occluder: None,
        });
    }
    for &(px, py) in screen_points {
        if !px.is_finite() || !py.is_finite() {
            return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                code: "window_stack_unverified",
                detail: "non_finite_screen_point",
                message: "Target screen point is not finite; desktop input was refused before dispatch.",
                next_step: "Observe the window again and pass valid finite coordinates.",
                redacted_occluder: None,
            });
        }
    }

    let is_overlay = |w: &LiveWindowRecord| -> bool {
        overlay_window_ids.contains(&w.window_id)
            || w.is_goat_overlay
            || target.overlay_pid.is_some_and(|opid| opid == w.pid)
    };

    let target_match = live_windows
        .iter()
        .enumerate()
        .find(|(_, w)| w.window_id == target.window_id && w.pid == target.pid && w.is_on_screen);

    // Minimized and off-Space windows may be absent. Background AX still requires a live PID,
    // verifiable browser privacy and no elevated security prompt.
    let Some((target_pos, target_win)) = target_match else {
        if delivery_mode == DeliveryMode::BackgroundElement {
            if !target.target_pid_alive {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "target_missing",
                    detail: "target_pid_not_alive",
                    message: "The target process is no longer running; nothing was sent.",
                    next_step: "Re-launch or re-bind the target application before acting again.",
                    redacted_occluder: None,
                });
            }
            if target.private_mode_enabled
                && !target.helper_verifies_private_titles
                && is_browser_bundle(target.bundle_id.as_deref())
            {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "window_stack_unverified",
                    detail: "browser_title_unreadable",
                    message: "Could not verify whether this off-screen browser window is private; desktop input was refused.",
                    next_step: "Bring the browser window on screen and ensure Screen Recording permission is granted.",
                    redacted_occluder: None,
                });
            }
            for win in live_windows {
                if !win.is_on_screen || win.layer <= 0 || is_overlay(win) {
                    continue;
                }
                if is_excluded_window(win) && !win.is_host_owned {
                    return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                        code: "app_excluded",
                        detail: "security_prompt_overlay",
                        message: "A protected system or security window is active above the target; nothing was sent.",
                        next_step: "Wait for the person to dismiss the protected system prompt, then observe and retry.",
                        redacted_occluder: Some(redact_peer_window_metadata(
                            win,
                            target.pid,
                            target.private_mode_enabled,
                        )),
                    });
                }
            }
            return DesktopTargetSafetyOutcome::Safe;
        }
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "target_missing",
            detail: "window_not_on_screen",
            message: "The target window is no longer visible on screen; nothing was sent.",
            next_step: "Observe or re-bind the target window before acting again.",
            redacted_occluder: None,
        });
    };

    if is_blocked_target_window(target_win) {
        let is_script_runner = target_win
            .bundle_id
            .as_deref()
            .is_some_and(is_script_runner_bundle);
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "app_excluded",
            detail: if is_script_runner {
                SCRIPT_RUNNER_EXCLUDED_DETAIL
            } else {
                "target_window_excluded"
            },
            message: if is_script_runner {
                SCRIPT_RUNNER_EXCLUDED_MESSAGE
            } else {
                "This window is excluded from desktop automation by safety policy."
            },
            next_step: if is_script_runner {
                SCRIPT_RUNNER_EXCLUDED_NEXT_STEP
            } else {
                "Target an approved non-excluded application window instead."
            },
            redacted_occluder: Some(redact_peer_window_metadata(
                target_win,
                target.pid,
                target.private_mode_enabled,
            )),
        });
    }

    if is_private_window(target_win, target.private_mode_enabled) {
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "private_surface",
            detail: "target_private_browsing",
            message: "This window is a private browsing surface; desktop input was refused.",
            next_step: "Use a standard non-private window instead.",
            redacted_occluder: Some(redact_peer_window_metadata(
                target_win,
                target.pid,
                target.private_mode_enabled,
            )),
        });
    }

    if is_unreadable_private_browser_with_fallback(
        target_win,
        target.bundle_id.as_deref(),
        target.private_mode_enabled,
        target.helper_verifies_private_titles,
    ) {
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "window_stack_unverified",
            detail: "browser_title_unreadable",
            message: "Could not verify whether this browser window is private; desktop input was refused.",
            next_step: "Ensure Screen Recording permission is granted or use the Computer Use helper.",
            redacted_occluder: None,
        });
    }

    // Compare layer before z-order. Ignore hidden and desktop windows, cursor overlays and
    // ordinary same-app menus, sheets and popovers.
    let front_windows: Vec<&LiveWindowRecord> = live_windows
        .iter()
        .enumerate()
        .filter(|(idx, w)| {
            if w.window_id == target_win.window_id {
                return false;
            }
            if !w.is_on_screen || w.layer < 0 || !w.alpha.is_finite() || w.alpha <= 0.01 {
                return false;
            }
            if is_overlay(w) {
                return false;
            }
            if w.pid == target_win.pid
                && !is_private_window(w, target.private_mode_enabled)
                && !is_blocked_target_window(w)
            {
                return false;
            }
            if !w.bounds.w.is_finite()
                || !w.bounds.h.is_finite()
                || w.bounds.w <= 0.0
                || w.bounds.h <= 0.0
            {
                return false;
            }
            w.z_order < target_win.z_order || (w.z_order == target_win.z_order && *idx < target_pos)
        })
        .map(|(_, w)| w)
        .collect();

    let center_point = rect_center(target_win.bounds);
    let is_visible_normal_candidate = |w: &LiveWindowRecord| -> bool {
        w.is_on_screen
            && w.alpha.is_finite()
            && w.alpha > 0.01
            && !is_overlay(w)
            && w.bounds.w.is_finite()
            && w.bounds.h.is_finite()
            && w.bounds.w > 0.0
            && w.bounds.h > 0.0
    };
    let frontmost_any_layer_id = live_windows
        .iter()
        .find(|w| w.layer >= 0 && is_visible_normal_candidate(w))
        .map(|w| w.window_id);
    // macOS lists the Dock, menu bar and Control Center above layer 0. Check the target's own
    // layer too.
    let frontmost_target_layer_id = live_windows
        .iter()
        .find(|w| w.layer == target_win.layer && is_visible_normal_candidate(w))
        .map(|w| w.window_id);

    // Elevated security prompts block all modes. Keyboard also checks frontmost excluded or
    // private windows and excluded coverage. GOAT's own coverage alone is harmless.
    for front in &front_windows {
        let excluded = is_excluded_window(front);
        let private = is_private_window(front, target.private_mode_enabled);
        let unreadable_browser = is_unreadable_private_browser(
            front,
            target.private_mode_enabled,
            target.helper_verifies_private_titles,
        );
        let is_frontmost = frontmost_target_layer_id == Some(front.window_id)
            || frontmost_any_layer_id == Some(front.window_id)
            || front.z_order == 0;

        let covers_center =
            center_point.is_some_and(|(cx, cy)| rect_contains_point(front.bounds, cx, cy));
        if excluded && front.layer > 0 && !front.is_host_owned {
            return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                code: "app_excluded",
                detail: "security_prompt_overlay",
                message: "A protected system or security window is active above the target; nothing was sent.",
                next_step: "Wait for the person to dismiss the protected system prompt, then observe and retry.",
                redacted_occluder: Some(redact_peer_window_metadata(
                    front,
                    target.pid,
                    target.private_mode_enabled,
                )),
            });
        }

        if delivery_mode == DeliveryMode::Keyboard {
            let blocks_keyboard_excluded = excluded
                && ((!front.is_host_owned && (covers_center || front.layer > target_win.layer))
                    || is_frontmost);
            if blocks_keyboard_excluded {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "app_excluded",
                    detail: "excluded_window_frontmost",
                    message: "A protected or excluded window is in front of the keyboard target; nothing was sent.",
                    next_step: "Dismiss or move the excluded window before typing.",
                    redacted_occluder: Some(redact_peer_window_metadata(
                        front,
                        target.pid,
                        target.private_mode_enabled,
                    )),
                });
            }
            if private && (covers_center || is_frontmost) {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "private_surface",
                    detail: "private_window_frontmost",
                    message: "A private browsing window is in front of the keyboard target; nothing was sent.",
                    next_step: "Move focus back to the approved non-private window before typing.",
                    redacted_occluder: Some(redact_peer_window_metadata(
                        front,
                        target.pid,
                        target.private_mode_enabled,
                    )),
                });
            }
            if unreadable_browser && (covers_center || is_frontmost) {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "window_stack_unverified",
                    detail: "occluding_browser_title_unreadable",
                    message: "An occluding browser window could not be verified as non-private; nothing was sent.",
                    next_step: "Bring the target window to front or ensure Screen Recording access.",
                    redacted_occluder: Some(redact_peer_window_metadata(
                        front,
                        target.pid,
                        target.private_mode_enabled,
                    )),
                });
            }
        }
    }

    if delivery_mode != DeliveryMode::CoordinateOrForeground {
        return DesktopTargetSafetyOutcome::Safe;
    }

    let check_points: Vec<(f64, f64)> = if !screen_points.is_empty() {
        screen_points.to_vec()
    } else if let Some(center) = center_point {
        vec![center]
    } else {
        return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
            code: "window_stack_unverified",
            detail: "target_bounds_invalid",
            message: "Target window bounds could not be verified; nothing was sent.",
            next_step: "Observe the window again before acting.",
            redacted_occluder: None,
        });
    };

    for &(px, py) in &check_points {
        for front in &front_windows {
            if !rect_contains_point(front.bounds, px, py) {
                continue;
            }
            let summary =
                redact_peer_window_metadata(front, target.pid, target.private_mode_enabled);
            if is_excluded_window(front) {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "app_excluded",
                    detail: "point_occluded_by_excluded_window",
                    message: "The target point is covered by a protected or excluded window; nothing was sent.",
                    next_step: "Move or close the covering window, or use an approved non-occluded target.",
                    redacted_occluder: Some(summary),
                });
            }
            if is_private_window(front, target.private_mode_enabled) {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "private_surface",
                    detail: "point_occluded_by_private_window",
                    message: "The target point is covered by a private browsing window; nothing was sent.",
                    next_step: "Move or close the private window before clicking this target.",
                    redacted_occluder: Some(summary),
                });
            }
            if is_unreadable_private_browser(
                front,
                target.private_mode_enabled,
                target.helper_verifies_private_titles,
            ) {
                return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                    code: "window_stack_unverified",
                    detail: "point_occluded_by_unverified_browser",
                    message: "The target point is covered by a browser window whose privacy status could not be verified; nothing was sent.",
                    next_step: "Bring the target window to front before retrying.",
                    redacted_occluder: Some(summary),
                });
            }
            return DesktopTargetSafetyOutcome::Unsafe(DesktopTargetUnsafeRefusal {
                code: "window_occluded",
                detail: "point_occluded_by_peer_window",
                message: "The target point is occluded by another window in front of it; nothing was sent.",
                next_step: "Call app.bringToFront() or target an unoccluded element before retrying.",
                redacted_occluder: Some(summary),
            });
        }
    }

    DesktopTargetSafetyOutcome::Safe
}

/// Resolve global points including drag start, midpoint and end. Offset `window_points` by the
/// window basis. Scale Windows/Linux `snapshot_id` pixels to window bounds before offsetting
/// (see input_reply.rs). Other coordinates are already global.
pub fn resolve_screen_points_for_input(
    tool: &str,
    forwarded: &Map<String, Value>,
    window_point: Option<(f64, f64)>,
    window_bounds: Option<Rect>,
    screenshot_pixels: Option<(f64, f64)>,
) -> (DeliveryMode, Vec<(f64, f64)>) {
    let explicit_foreground = forwarded
        .get("delivery_mode")
        .or_else(|| forwarded.get("delivery"))
        .and_then(Value::as_str)
        .is_some_and(|d| d.eq_ignore_ascii_case("foreground"))
        || forwarded.get("foreground") == Some(&Value::Bool(true));

    if matches!(
        tool,
        "type_text" | "type_text_chars" | "press_key" | "hotkey"
    ) {
        let mode = if explicit_foreground {
            DeliveryMode::CoordinateOrForeground
        } else {
            DeliveryMode::Keyboard
        };
        let pts = window_bounds
            .and_then(rect_center)
            .into_iter()
            .collect::<Vec<_>>();
        return (mode, pts);
    }

    if tool == "bring_to_front" {
        let pts = window_bounds
            .and_then(rect_center)
            .into_iter()
            .collect::<Vec<_>>();
        return (DeliveryMode::BackgroundElement, pts);
    }

    let is_window_points =
        forwarded.get("coordinate_space").and_then(Value::as_str) == Some("window_points");
    let has_snapshot_id = forwarded
        .get("snapshot_id")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let origin = forwarded
        .get("window_basis")
        .and_then(|v| {
            let x = v.get("x")?.as_f64()?;
            let y = v.get("y")?.as_f64()?;
            (x.is_finite() && y.is_finite()).then_some((x, y))
        })
        .or_else(|| window_bounds.map(|b| (b.x, b.y)));

    let to_screen = |wx: f64, wy: f64| -> Option<(f64, f64)> {
        if !wx.is_finite() || !wy.is_finite() {
            return None;
        }
        if is_window_points {
            let (ox, oy) = origin?;
            Some((ox + wx, oy + wy))
        } else if has_snapshot_id {
            if let (Some(bounds), Some((pw, ph))) = (window_bounds, screenshot_pixels)
                && bounds.x.is_finite()
                && bounds.y.is_finite()
                && bounds.w.is_finite()
                && bounds.h.is_finite()
                && bounds.w > 0.0
                && bounds.h > 0.0
                && pw.is_finite()
                && ph.is_finite()
                && pw > 0.0
                && ph > 0.0
            {
                return Some((
                    bounds.x + (wx / pw) * bounds.w,
                    bounds.y + (wy / ph) * bounds.h,
                ));
            }
            let (ox, oy) = origin?;
            Some((ox + wx, oy + wy))
        } else {
            Some((wx, wy))
        }
    };

    if tool == "drag" {
        let mut pts = Vec::new();
        let from = forwarded
            .get("from_x")
            .and_then(Value::as_f64)
            .zip(forwarded.get("from_y").and_then(Value::as_f64))
            .and_then(|(x, y)| to_screen(x, y));
        let to = forwarded
            .get("to_x")
            .and_then(Value::as_f64)
            .zip(forwarded.get("to_y").and_then(Value::as_f64))
            .and_then(|(x, y)| to_screen(x, y));
        if let Some(f) = from {
            pts.push(f);
        }
        if let (Some((fx, fy)), Some((tx, ty))) = (from, to) {
            pts.push(((fx + tx) / 2.0, (fy + ty) / 2.0));
        }
        if let Some(t) = to {
            pts.push(t);
        }
        if !pts.is_empty() || explicit_foreground {
            return (DeliveryMode::CoordinateOrForeground, pts);
        }
        return (DeliveryMode::BackgroundElement, Vec::new());
    }

    let has_coord = window_point.is_some()
        || (forwarded.get("x").and_then(Value::as_f64).is_some()
            && forwarded.get("y").and_then(Value::as_f64).is_some());
    if has_coord {
        let pt = window_point
            .and_then(|(wx, wy)| {
                let (ox, oy) = origin?;
                Some((ox + wx, oy + wy))
            })
            .or_else(|| {
                forwarded
                    .get("x")
                    .and_then(Value::as_f64)
                    .zip(forwarded.get("y").and_then(Value::as_f64))
                    .and_then(|(x, y)| to_screen(x, y))
            });
        return (
            DeliveryMode::CoordinateOrForeground,
            pt.into_iter().collect(),
        );
    }

    if explicit_foreground {
        let pts = window_bounds
            .and_then(rect_center)
            .into_iter()
            .collect::<Vec<_>>();
        return (DeliveryMode::CoordinateOrForeground, pts);
    }

    (DeliveryMode::BackgroundElement, Vec::new())
}

/// Coverage at or above this counts as fully covered.
pub const FULLY_COVERED: f64 = 0.999;

/// The share of target that covering hides together, from 0.0 to 1.0. Overlaps count once: both
/// axes are cut at every edge and each cell is either covered or not.
pub fn target_occlusion_coverage(target: Rect, covering: &[Rect]) -> f64 {
    let valid =
        |r: &Rect| [r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()) && r.w > 0.0 && r.h > 0.0;
    if !valid(&target) {
        return 0.0;
    }
    let (right, bottom) = (target.x + target.w, target.y + target.h);
    let clipped: Vec<(f64, f64, f64, f64)> = covering
        .iter()
        .filter(|r| valid(r))
        .map(|r| {
            (
                r.x.max(target.x),
                r.y.max(target.y),
                (r.x + r.w).min(right),
                (r.y + r.h).min(bottom),
            )
        })
        .filter(|(x0, y0, x1, y1)| x1 > x0 && y1 > y0)
        .collect();
    let cuts = |edges: &mut Vec<f64>| {
        edges.sort_by(f64::total_cmp);
        edges.dedup();
    };
    let mut xs: Vec<f64> = clipped.iter().flat_map(|r| [r.0, r.2]).collect();
    cuts(&mut xs);
    let mut covered = 0.0;
    for column in xs.windows(2) {
        let mut spans: Vec<(f64, f64)> = clipped
            .iter()
            .filter(|r| r.0 <= column[0] && r.2 >= column[1])
            .map(|r| (r.1, r.3))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reached = f64::NEG_INFINITY;
        for (top, end) in spans {
            covered += (end - top.max(reached)).max(0.0) * (column[1] - column[0]);
            reached = reached.max(end);
        }
    }
    (covered / (target.w * target.h)).clamp(0.0, 1.0)
}

/// Minimum `cua-driver` version that owns live OS window-stack occlusion and security-prompt
/// verification (`PlatformDriverOwned`). Older drivers fail closed on mutating input.
pub const DRIVER_WINDOW_STACK_SAFETY_MIN_VERSION: &str = "0.73.1-goat.14";

/// Whether the driver can enforce live occlusion and security-prompt checks.
pub fn driver_supports_window_stack_safety(version: &str) -> bool {
    crate::cua::desktop::input_plan::driver_version_at_least(
        version,
        DRIVER_WINDOW_STACK_SAFETY_MIN_VERSION,
    )
}

/// Delegate live checks to the platform driver while retaining host baseline guards.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemLiveWindowStackProbe;

impl LiveWindowStackProbe for SystemLiveWindowStackProbe {
    fn snapshot(&self) -> WindowStackProbeResult {
        WindowStackProbeResult::PlatformDriverOwned
    }
}

/// Test-only passthrough probe for fake-driver unit tests that synthesize non-existent PIDs/windows.
/// Strictly `#[cfg(test)]` — cannot be compiled into production builds.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub struct TestPassthroughWindowStackProbe;

#[cfg(test)]
impl LiveWindowStackProbe for TestPassthroughWindowStackProbe {
    fn snapshot(&self) -> WindowStackProbeResult {
        WindowStackProbeResult::TestPassthrough
    }
}

#[cfg(test)]
#[path = "window_stack_tests.rs"]
mod tests;
