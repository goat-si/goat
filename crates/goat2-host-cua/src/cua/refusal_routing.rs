//! Structured driver refusal routing, 2-Tier Safety Boundary, and 4-class recovery classification.
use super::screen_error::{ScreenRunError, fail};
pub use goat2_host_screen::screen::app_port::SafeRefusalCode;
use serde_json::{Map, Value};

/// 2-Tier Safety Boundary for driver refusals.
///
/// - [RefusalTier::HardBlock] (Tier 1): Closed allowlist of genuine OS TCC/security, human
///   stop/intervention/lock, excluded/secret surfaces, and explicit consent/approval guards.
///   Always fails closed (`Err(AppError)` -> `throw ScreenError`).
/// - [RefusalTier::PassThrough] (Tier 2): Open default for all operational refusals and ANY
///   unknown/future driver refusal code. Returns non-fatal structured `RefusedResult` so the
///   cell continues and adapts by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalTier {
    HardBlock,
    PassThrough,
}

/// Closed Tier 1 allowlist: genuine security, OS TCC/elevation/portal, human stop/lock,
/// secret/excluded surface, and explicit approval/policy boundaries.
const TIER1_HARD_BLOCK_CODES: &[&str] = &[
    // 1) OS TCC / permission / elevation / portal hard stops
    "accessibility_denied",
    "screen_recording_denied",
    "automation_denied",
    "automation_not_allowed",
    "automation_pending",
    "os_permission_prompt_requires_trusted_host",
    "computer_use_permission_missing",
    "computer_use_permission_pending",
    "permission_required",
    "permissions_pending",
    "permission_denied",
    // Windows UAC / UIPI / Session 0 / missing driver (WL-402)
    "secure_desktop",
    "uac_prompt",
    "os_security_prompt",
    "uipi_blocked",
    "uipi_elevation_mismatch",
    "elevated_window",
    "elevated_window_restricted",
    // The pinned Windows driver's UIPI and swallowed-input refusals.
    "target_elevated",
    "input_preflight_failed",
    "background_uipi_blocked",
    "sendinput_swallowed",
    "input_swallowed",
    "session_0",
    "non_interactive_session",
    "uia_helper_missing",
    "smart_app_control",
    "driver_missing",
    "computer_use_driver_missing",
    "computer_use_unavailable",
    // Linux Wayland portal / no display (WL-402)
    "wayland_portal_denied",
    "wayland_portal_cancelled",
    "portal_consent_required",
    "display_unavailable",
    "no_display",
    "xdg_runtime_dir_invalid",
    // Linux session preflight (no driver started) and the compositor's operator approval
    "dbus_session_unavailable",
    "wayland_session_unsupported",
    "wayland_backend_disabled",
    "pending_operator_approval",
    // 2) Human stop / intervention / lock / pause
    "stopped",
    "stopped_by_person",
    "aborted_by_user",
    "input_cancelled",
    "user_intervened",
    "user_interacting",
    "user_actively_typing",
    "recent_hid_keydown_would_misdirect",
    "foreground_user_active",
    "paused",
    "screen_paused",
    "screen_locked",
    "user_in_control",
    "computer_use_emergency_stopped",
    "computer_use_disabled",
    // 3) Blocked / private / secret / excluded surfaces
    "app_excluded",
    "self_ui_hard_excluded",
    "self_ui_lease_refused",
    // A protected vault or one-time-code app (password managers, authenticators, wallets).
    "hard_denied_app",
    "computer_denylist_refused",
    "blocked_url",
    "private",
    "private_mode",
    "secure_input_active",
    "secure_field",
    "password_field_protected",
    "security_prompt",
    "security_prompt_active",
    "security_prompt_protected",
    "browser_surface_required",
    "webapp_shim_unsupported",
    // 4) Explicit approval / consent / policy guards & peer revocation
    "computer_use_permission_declined",
    "app_not_approved",
    "app_not_allowed",
    "foreground_not_approved",
    "authorization_required",
    "authorization_declined",
    "authorization_canceled",
    "authorization_expired",
    "authorization_revoked",
    "confirmation_required",
    "consent_required",
    "approval_required",
    "interactive_auth_required",
    "requires_user_approval",
    "plan_mode_read_only",
    "chat_send_requires_flag",
    "destructive_shortcut_requires_flag",
    "clipboard_paste_blocked",
    "unrestricted_disabled",
    "session_revoked",
    "unauthorized_peer",
    "lease_root_unavailable",
    "driver_stop_unconfirmed",
];

/// Classifies a refusal into Tier 1 (`HardBlock`, closed allowlist) or Tier 2 (`PassThrough`,
/// open default — including every unknown/future driver code).
pub fn classify_refusal_tier(raw_code: Option<&str>, host_code: &str) -> RefusalTier {
    let matches_tier1 = |code: &str| {
        let lower = code.trim().to_ascii_lowercase();
        TIER1_HARD_BLOCK_CODES.contains(&lower.as_str())
    };
    if raw_code.is_some_and(matches_tier1) || matches_tier1(host_code) {
        RefusalTier::HardBlock
    } else {
        RefusalTier::PassThrough
    }
}

/// PII-free static guidance returned to cells for Tier 2 Pass-Through refusals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassThroughGuidance {
    pub reason: &'static str,
    pub next_step: &'static str,
    pub next_call: Option<&'static str>,
    pub playbook: Option<&'static str>,
    pub recovery_action: RecoveryAction,
}

const WINDOW_NOT_KEY: &str = "Menus and keys also need the active window, so do not retry app.menu or keys on this window from the background. Call await app.bringToFront(), retry the step, then await app.endForeground(). Without foreground approval, bind a window from candidateWindows or screen.discover() with screen.app({ bundleId, windowId }), or act by element number or setValue.";
/// An open sheet or panel keeps the key focus on macOS, whatever is brought to the front.
const WINDOW_NOT_KEY_MACOS: &str = "If a sheet, dialog or Open/Save panel of this app is open, it holds the keyboard and bringToFront() cannot change that: call await app.observe(), then finish or cancel it with its own controls. Otherwise: Menus and keys also need the key window, so do not retry app.menu or keys on this window from the background. Call await app.bringToFront(), retry the step, then await app.endForeground(). Without foreground approval, bind a window from candidateWindows or screen.discover() with screen.app({ bundleId, windowId }), or act by element number or setValue.";

const BACKGROUND_UNAVAILABLE_MACOS: &str = "Do not repeat the refused step from the background; that includes app.menu(...) and app.rightClick(...). Observe first. If a file panel or sheet is open, finish or dismiss it before anything else: app.bringToFront() cannot make the parent window key while it is open. Otherwise use an element number, setValue or another control of the window, or call await app.bringToFront(), retry the step once, then await app.endForeground(). If app.menu(...) is still refused in front, the item is most likely switched off (set up the selection or mode it needs) or the app has no such menu (use the window's own control).";
const BACKGROUND_UNAVAILABLE_WINDOWS: &str = "Do not repeat the refused step from the background; modifier chords, some right-clicks, and app.menu(...) on modern non-HMENU apps (WinUI/UWP/WPF/Electron) require another route or foreground focus. Observe first. If a modal or file dialog is open, finish or dismiss it with its own controls first. Otherwise use a UIA element number, setValue, or another control of the window, or call await app.bringToFront(), retry the step once, then await app.endForeground(). If app.menu(...) is still refused on a non-HMENU app, use the window's UIA menu controls from observe() or a keyboard shortcut instead.";
const BACKGROUND_UNAVAILABLE_LINUX: &str = "Do not repeat the refused step from the background; modifier chords or compositor restrictions may require another route or foreground focus. Observe first. If a modal dialog or file chooser is open, finish or dismiss it first. Otherwise use an AT-SPI element number, setValue, or another control of the window, or call await app.bringToFront(), retry the step once, then await app.endForeground().";

const NOT_EDITABLE_MACOS: &str = "Try background app.setValue(ref, text) first (zero focus steal) when AXTextArea/AXTextField supports AXValue, then verify via observe(); otherwise click the input or use bringToFront() + click + type.";
const NOT_EDITABLE_OTHER: &str = "Try background app.setValue(ref, text) first (zero focus steal) when the control supports setValue, then verify via observe(); otherwise click the input or use bringToFront() + click + type.";

/// Host-cataloged static hint, playbook slug, and safe fallback guidance for Tier 2 refusals.
/// Never returns `RecoveryAction::Stop` or `RecoveryAction::AskUser` for Tier 2 codes.
pub fn pass_through_guidance(code: &str) -> PassThroughGuidance {
    pass_through_guidance_for_os(code, std::env::consts::OS)
}

/// Pure OS-dispatch version of [pass_through_guidance] for cross-OS verification.
pub fn pass_through_guidance_for_os(code: &str, os: &str) -> PassThroughGuidance {
    let is_macos = os == "macos";
    let macos_multi_window_playbook = is_macos.then_some("multi-window-appkit");
    match code.trim().to_ascii_lowercase().as_str() {
        // The app's menus and keys need its key window too (a background `app.menu` refuses with
        // this same code), so the recovery brings the app forward or moves to another window.
        "window_not_key" | "focused_window_mismatch" => PassThroughGuidance {
            reason: "Target window is not the app's key window; nothing was sent.",
            next_step: if is_macos {
                WINDOW_NOT_KEY_MACOS
            } else {
                WINDOW_NOT_KEY
            },
            next_call: Some("await app.bringToFront()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "panel_key_not_bound" => PassThroughGuidance {
            reason: if is_macos {
                "The requested key could not be bound to the active sheet; nothing was sent."
            } else {
                "The requested key could not be bound to the active modal dialog; nothing was sent."
            },
            next_step: if is_macos {
                "Call await app.observe(), then use a control the sheet exposes by element number or id. Do not replay raw Return or Escape until the sheet's control is observed."
            } else {
                "Call await app.observe(), then use a control the modal dialog exposes by element number or id. Do not replay raw Return or Escape until the dialog's control is observed."
            },
            next_call: Some("await app.observe()"),
            playbook: is_macos.then_some("xpc-sheets-dialogs"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "input_busy"
        | "user_busy"
        | "desktop_busy"
        | "desktop_lease_unavailable"
        | "lock_timeout"
        | "window_moving"
        | "hit_test_unstable"
        | "temporary_unavailable"
        | "session_cleanup_pending" => PassThroughGuidance {
            reason: "Desktop input or user activity was momentarily busy; nothing was sent.",
            next_step: "Yield briefly (or wait retryAfterMs if given), re-observe, and retry the step once. Preserve any user changes and never replay an input whose effect is uncertain.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::Retry,
        },
        "session_ended" | "session_not_started" | "session_unavailable" => PassThroughGuidance {
            reason: "The computer use session expired and is being recovered; nothing was sent.",
            next_step: "Re-observe the window and retry the step.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::Retry,
        },
        "pointer_busy" | "desktop_pointer_busy" => PassThroughGuidance {
            reason: "The pointer is currently busy; nothing was sent.",
            next_step: "Wait briefly (or retryAfterMs if given), observe, and retry.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::Retry,
        },
        "not_editable" => PassThroughGuidance {
            reason: "Target element is not editable or did not accept focus; nothing was sent.",
            next_step: if is_macos {
                NOT_EDITABLE_MACOS
            } else {
                NOT_EDITABLE_OTHER
            },
            next_call: Some("await app.setValue(ref, text)"),
            playbook: Some("electron-webview"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "action_unavailable"
        | "control_unsupported"
        | "pattern_not_supported"
        | "input_delivery_unavailable" => PassThroughGuidance {
            reason: "This accessibility action or control pattern is not supported here; nothing was sent.",
            next_step: "Observe available controls/actions and use an alternative route (click, setValue, menu, or shortcut).",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "menu_path_unavailable" | "option_not_found" => PassThroughGuidance {
            reason: "The requested menu path or option was not available; nothing was sent.",
            next_step: "Verify the menu/control via observe() or use a keyboard shortcut or button instead.",
            next_call: Some("await app.observe()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        // The app may turn the item off only while it is in the background. The person's screen is still not
        // taken for a menu command, so no step here names the foreground as a way out.
        "menu_item_disabled" => PassThroughGuidance {
            reason: "The menu item is disabled right now; the command did not run.",
            next_step: "Do not take the foreground or click the menu open for this. The command may need a selection, focus or mode it does not have, or the app may turn it off while it is in the background: observe, use the window's own control for the same command if it has one, or set up what the command needs and call app.menu again.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "element_disabled" | "element_not_visible" | "element_bounds_unavailable" => {
            PassThroughGuidance {
                reason: "The target element is disabled, hidden, or has no bounds; nothing was sent.",
                next_step: "Re-observe, scroll the control into view, or pick an enabled control.",
                next_call: Some("await app.observe()"),
                playbook: None,
                recovery_action: RecoveryAction::UseDifferentTool,
            }
        }
        // A list or table row (Finder List View) has no press action of its own: clicking it again
        // or waiting does not help (live field retro 20261211.1), so the step changes route.
        "element_not_actionable" => PassThroughGuidance {
            reason: "The target element has no action it can perform, as with a list or table row; nothing was sent.",
            next_step: "Do not retry the same click. Select rows with the keyboard (Edit > Select All, then Up/Down or shift+Up/Down), act on a control inside the row, or pass an action the observation lists with click(n, { action }).",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        // Also the driver's answer to app.menu and a right click, so no step here may lead back to them from the
        // background. On macOS bringToFront cannot help while a sheet holds the keyboard of its parent window.
        "background_unavailable" => PassThroughGuidance {
            reason: "Background delivery was refused for this control or window state; nothing was sent.",
            next_step: match os {
                "macos" => BACKGROUND_UNAVAILABLE_MACOS,
                "windows" => BACKGROUND_UNAVAILABLE_WINDOWS,
                _ => BACKGROUND_UNAVAILABLE_LINUX,
            },
            next_call: Some("await app.observe()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "background_occluded"
        | "target_occluded"
        | "titlebar_would_raise_window"
        | "sheet_or_modal_on_target_window"
        | "select_menu_would_raise_window"
        | "foreign_overlay_above_granted"
        | "hit_test_foreign_pid"
        | "focused_element_foreign_pid"
        | "focused_element_not_at_point"
        | "mouse_containment_unverifiable"
        | "keyboard_containment_unverifiable"
        | "off_space_containment_unverifiable"
        | "window_minimized"
        | "window_occluded"
        | "window_stack_occluded" => PassThroughGuidance {
            reason: "Background delivery was refused for this control or window state; nothing was sent.",
            next_step: if is_macos {
                "Re-observe and switch route: use an AX element number, setValue, menu(), Window menu focus, or another unobstructed control."
            } else {
                "Re-observe and switch route: use an element number, setValue, another unobstructed control, or call await app.bringToFront(), retry once, then await app.endForeground()."
            },
            next_call: Some("await app.observe()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "stage_manager_thumbnail" => PassThroughGuidance {
            reason: if is_macos {
                "This window is parked in the macOS Stage Manager thumbnail strip and cannot receive capture or background pointer input; nothing was sent."
            } else {
                "This window is parked off the active desktop stage and cannot receive capture or background pointer input; nothing was sent."
            },
            next_step: "Bring the window onto the active stage with app.bringToFront() (or pick an active window from screen.discover()) before capturing or clicking.",
            next_call: Some("await screen.discover()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "foreground_unavailable" => PassThroughGuidance {
            reason: "The window could not be brought to the front; nothing was sent.",
            next_step: if is_macos {
                "Re-observe or switch window via app.menu(['Window', title]) and continue."
            } else {
                "Re-observe, verify the target window is open and not minimized via screen.discover(), or act on another control and continue."
            },
            next_call: Some("await app.observe()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "save_panel_restricted" => PassThroughGuidance {
            reason: "The Open/Save panel refused this name, path or step; nothing was sent.",
            next_step: "Read detail for the rule that fired, then use a visible name and a plain folder path; otherwise dismiss the panel with Escape and ask the person to choose the file.",
            next_call: Some("await app.observe()"),
            playbook: Some("xpc-sheets-dialogs"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "capture_excluded" => PassThroughGuidance {
            reason: "This window keeps its contents out of screen captures (or is minimized); nothing was sent.",
            next_step: "Use app.observe() accessibility elements instead of pixels, or bring a minimized window to the front first.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "stale_element_token"
        | "stale_geometry"
        | "stale_snapshot"
        | "stale_observation"
        | "stale_target"
        | "desktop_changed"
        | "stale_basis"
        | "target_changed"
        | "window_geometry_changed"
        | "capture_frame_mismatch"
        | "capture_not_found"
        | "capture_expired"
        | "capture_generation_mismatch"
        | "capture_target_mismatch"
        | "capture_action_refused"
        | "identity_not_unique"
        | "identity_unproven"
        | "ambiguous_target" => PassThroughGuidance {
            reason: "The element or window geometry changed since the last observation; nothing was sent.",
            next_step: "Call app.observe() (or app.screenshot() for pixel clicks) and retry with the fresh reference.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "inter_field_fresh_view_blocked" => PassThroughGuidance {
            reason: "The window needs a fresh observation before acting on another field; nothing was sent.",
            next_step: "Call app.observe() to capture a fresh view of the window before acting on the next field.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "screenshot_required" => PassThroughGuidance {
            reason: "No cached backing frame matches this window; nothing was sent.",
            next_step: "Take a fresh app.screenshot() before clicking pixels.",
            next_call: Some("await app.screenshot()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "ambiguous_window_target" => PassThroughGuidance {
            reason: "Multiple windows or only off-screen/non-visible windows matched this app; nothing was sent.",
            next_step: "Call screen.discover() and bind the exact window with screen.app({ bundleId, windowId }), or bring an off-screen/minimized window forward before invoking menus.",
            next_call: Some("await screen.discover()"),
            playbook: macos_multi_window_playbook,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "window_id_not_found" | "window_target_not_found" | "window_target_resolution_failed" => {
            PassThroughGuidance {
                reason: "The bound window is no longer present; nothing was sent.",
                next_step: "Call screen.discover() and bind an open window.",
                next_call: Some("await screen.discover()"),
                playbook: None,
                recovery_action: RecoveryAction::UseDifferentTool,
            }
        }
        "timeout" | "ax_timeout" | "uia_timeout" => PassThroughGuidance {
            reason: "The driver timed out before delivering input; nothing was sent.",
            next_step: "Re-observe and try an alternative control, menu item, or keyboard shortcut.",
            next_call: Some("await app.observe()"),
            playbook: Some("electron-webview"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "atspi_unavailable" | "atspi_disabled" => PassThroughGuidance {
            reason: "Accessibility tree (AT-SPI) is unavailable; nothing was sent.",
            next_step: "Continue using app.screenshot() with pixel clicks, keyboard shortcuts, or menus.",
            next_call: Some("await app.screenshot()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "window_not_responding" => PassThroughGuidance {
            reason: "The app is not responding (its window takes no messages); nothing was sent.",
            next_step: "Wait a few seconds, then observe and retry the step once. If the app still does not respond, tell the person that it hangs, or work in another app; never end it without being asked.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::Retry,
        },
        "no_compositor" | "x11_window_unredirected" => PassThroughGuidance {
            reason: "Window capture is unavailable without a compositor; nothing was sent.",
            next_step: "Continue via app.observe() accessibility elements, shortcuts, and menus.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        // The pinned Linux driver's operational refusals (platform-linux).
        "uinput_unavailable" => PassThroughGuidance {
            reason: "Background input needs a writable /dev/uinput, which this session does not offer; nothing was sent.",
            next_step: "Use an element number (accessibility action), setValue or menu(), or request foreground control.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "client_not_bound" | "client_xwayland" | "client_unattested" => PassThroughGuidance {
            reason: "This app does not take background pointer or key input on the compositor's agent seats; nothing was sent.",
            next_step: "Use an element number (accessibility action), the browser tools for a web page, or request foreground control.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "compositor_dpms_off" => PassThroughGuidance {
            reason: "The display is powered off (DPMS standby), so desktop input is refused until it is on; nothing was sent.",
            next_step: "Use accessibility actions (element numbers, setValue, menu), or ask the person to wake the display.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "popup_keyboard_grab" => PassThroughGuidance {
            reason: "An open popup holds the keyboard, so keys would be lost; nothing was sent.",
            next_step: "Dismiss the popup, or click its item by element number, then continue.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "wm_chord_unavailable" | "modified_pointer_unavailable" => PassThroughGuidance {
            reason: "This shortcut or modified drag cannot be delivered on this desktop route; nothing was sent.",
            next_step: "Use a menu item, an element number, an unmodified gesture, or request foreground control.",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "linux_hyprland_plugin_abi" | "linux-hyprland-plugin-abi" => PassThroughGuidance {
            reason: "The Hyprland agent input plugin is incompatible with Hyprland >= 0.57 (CWindow::getPID vs window->backend().pid()); nothing was sent.",
            next_step: "Rebuild the Hyprland plugin against Hyprland >= 0.57 (window->backend().pid()), or continue using AT-SPI element actions (app.observe()) or app.bringToFront().",
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        _ => PassThroughGuidance {
            reason: "The driver refused this step before input was sent.",
            next_step: if is_macos {
                "Re-observe and continue with an alternative route (Window menu, setValue/type, menu/hotkey, or another control)."
            } else {
                "Re-observe and continue with an alternative route (element number, setValue/type, hotkey, bringToFront(), or another control)."
            },
            next_call: Some("await app.observe()"),
            playbook: None,
            recovery_action: RecoveryAction::UseDifferentTool,
        },
    }
}

/// Whether the host guidance's `nextCall` wins over a driver-projected read for this code.
/// Re-reading a window does not make it the app's key window, so the driver's read-first call
/// for `window_not_key` would lead straight back into the same refusal.
pub fn host_next_call_preferred(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "window_not_key" | "panel_key_not_bound" | "focused_window_mismatch" | "menu_item_disabled"
    )
}

/// Projects a driver-supplied structured `next_call: { tool, arguments }` onto a closed
/// whitelist of safe read-only cell calls (never forwarding arbitrary driver strings).
pub fn project_safe_next_call(structured: Option<&Map<String, Value>>) -> Option<&'static str> {
    let next_call = structured
        .and_then(|m| {
            m.get("refusal")
                .and_then(Value::as_object)
                .and_then(|r| r.get("next_call"))
                .or_else(|| m.get("next_call"))
        })
        .and_then(Value::as_object)?;
    match next_call.get("tool").and_then(Value::as_str)? {
        "get_window_state" | "get_accessibility_tree" => Some("await app.observe()"),
        "list_windows" | "list_apps" => Some("await screen.discover()"),
        "screenshot" => Some("await app.screenshot()"),
        _ => None,
    }
}

/// Closed 4-class machine-actionable recovery classification for structured driver outcomes.
///
/// Hard safety invariant: any `partial`, `unverifiable`, `suspected_noop`, or `effect_started`
/// outcome MUST clamp to [RecoveryAction::UseDifferentTool] (never [RecoveryAction::Retry]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    Retry,
    AskUser,
    UseDifferentTool,
    Stop,
}

impl RecoveryAction {
    pub const ALL: &'static [Self] = &[
        Self::Retry,
        Self::AskUser,
        Self::UseDifferentTool,
        Self::Stop,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::AskUser => "ask_user",
            Self::UseDifferentTool => "use_different_tool",
            Self::Stop => "stop",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim() {
            "retry" => Some(Self::Retry),
            "ask_user" => Some(Self::AskUser),
            "use_different_tool" => Some(Self::UseDifferentTool),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }
}

/// Maps a pre-dispatch refusal error code into the closed 4-class [RecoveryAction].
pub fn recovery_action_for_refusal_code(code: Option<&str>) -> RecoveryAction {
    match code.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some(
            "pointer_busy"
            | "desktop_pointer_busy"
            | "desktop_busy"
            | "input_busy"
            | "user_busy"
            | "user_interacting"
            | "user_actively_typing"
            | "recent_hid_keydown_would_misdirect"
            | "foreground_user_active"
            | "permissions_pending"
            | "window_moving"
            | "stale_snapshot"
            | "capture_expired"
            | "hit_test_unstable"
            | "temporary_unavailable"
            | "session_cleanup_pending"
            | "session_ended"
            | "session_not_started"
            | "session_unavailable"
            | "lock_timeout"
            | "ax_timeout"
            | "uia_timeout"
            | "window_not_responding"
            | "lane_busy"
            | "primary_target_busy",
        ) => RecoveryAction::Retry,
        Some(
            "save_panel_restricted"
            | "security_prompt"
            | "security_prompt_active"
            | "security_prompt_protected"
            | "os_security_prompt"
            | "os_permission_prompt_requires_trusted_host"
            | "secure_desktop"
            | "uac_prompt"
            | "uipi_blocked"
            | "uipi_elevation_mismatch"
            | "elevated_window"
            | "elevated_window_restricted"
            | "uia_helper_missing"
            | "smart_app_control"
            | "driver_missing"
            | "computer_use_driver_missing"
            | "target_elevated"
            | "input_preflight_failed"
            | "background_uipi_blocked"
            | "sendinput_swallowed"
            | "input_swallowed"
            | "wayland_portal_denied"
            | "wayland_portal_cancelled"
            | "portal_consent_required"
            | "pending_operator_approval"
            | "permission_denied"
            | "accessibility_denied"
            | "screen_recording_denied"
            | "automation_denied"
            | "automation_not_allowed"
            | "automation_pending"
            | "confirmation_required"
            | "consent_required"
            | "approval_required"
            | "interactive_auth_required"
            | "requires_user_approval"
            | "secure_input_active"
            | "secure_field"
            | "password_field_protected"
            | "private_mode"
            | "private"
            | "screen_locked"
            | "app_excluded"
            | "self_ui_hard_excluded"
            | "self_ui_lease_refused"
            | "hard_denied_app"
            | "computer_denylist_refused",
        ) => RecoveryAction::AskUser,
        Some(
            "stopped_by_person"
            | "aborted_by_user"
            | "input_cancelled"
            | "session_0"
            | "non_interactive_session"
            | "display_unavailable"
            | "no_display"
            | "xdg_runtime_dir_invalid"
            | "dbus_session_unavailable"
            | "wayland_session_unsupported"
            | "wayland_backend_disabled"
            | "computer_use_unavailable"
            | "session_revoked"
            | "unauthorized_peer"
            | "lease_root_unavailable"
            | "desktop_lease_unavailable"
            | "capture_masking_unavailable"
            | "unsupported_platform"
            | "unrestricted_disabled"
            | "action_outcome_mismatch"
            | "typed_output_mismatch",
        ) => RecoveryAction::Stop,
        _ => RecoveryAction::UseDifferentTool,
    }
}

/// Enforces the hard safety clamp for 4-class recovery actions.
///
/// Any `partial`, `unverifiable`, `suspected_noop` (including `no_drop` / `not_applied` /
/// `unknown`), or `effect_started == true` outcome unconditionally clamps to
/// [RecoveryAction::UseDifferentTool] (re-observe / switch strategy; NEVER [RecoveryAction::Retry]),
/// even if a driver payload suggested `"retry"`.
pub fn clamp_recovery_action(
    effect: Option<&str>,
    effect_started: bool,
    raw_recovery_action: Option<RecoveryAction>,
    refusal_code: Option<&str>,
) -> RecoveryAction {
    let uncertain_or_partial = effect_started
        || matches!(
            effect.map(str::trim),
            Some(
                "partial"
                    | "unverifiable"
                    | "suspected_noop"
                    | "no_drop"
                    | "not_applied"
                    | "unknown"
            )
        );
    if uncertain_or_partial {
        return RecoveryAction::UseDifferentTool;
    }
    raw_recovery_action.unwrap_or_else(|| recovery_action_for_refusal_code(refusal_code))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredDriverRefusal {
    SavePanelRestricted,
    SecurityPrompt,
    PointerBusy,
    ConfirmationRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsYouGuidance {
    pub code: &'static str,
    pub refused: &'static str,
    pub detail: &'static str,
    pub title: &'static str,
    pub message: &'static str,
    pub next_step: String,
    pub requires_human: bool,
    pub retry_after_ms: Option<u64>,
}

pub fn classify_driver_refusal_code(code: &str) -> Option<StructuredDriverRefusal> {
    match code.to_ascii_lowercase().as_str() {
        "save_panel_restricted" => Some(StructuredDriverRefusal::SavePanelRestricted),
        "security_prompt"
        | "security_prompt_active"
        | "security_prompt_protected"
        | "os_security_prompt"
        | "os_permission_prompt_requires_trusted_host"
        | "secure_desktop"
        | "uac_prompt" => Some(StructuredDriverRefusal::SecurityPrompt),
        "pointer_busy" | "desktop_pointer_busy" => Some(StructuredDriverRefusal::PointerBusy),
        "confirmation_required"
        | "consent_required"
        | "approval_required"
        | "interactive_auth_required"
        | "requires_user_approval" => Some(StructuredDriverRefusal::ConfirmationRequired),
        _ => None,
    }
}

pub fn guidance_for(
    refusal: StructuredDriverRefusal,
    said: Option<&str>,
    retry_after_ms: Option<u64>,
) -> NeedsYouGuidance {
    let (code, refused, title, message, next, human) = match refusal {
        StructuredDriverRefusal::SavePanelRestricted => (
            "save_panel_restricted",
            "targetRefused",
            "File dialog needs you",
            "The Open/Save panel refused this name, path or step; nothing was sent.",
            "Use a visible name and a plain folder path, or dismiss the panel with Escape and ask the person to choose the file.",
            true,
        ),
        StructuredDriverRefusal::SecurityPrompt => (
            "security_prompt",
            "appNotAllowed",
            "Security prompt needs you",
            "This OS security or permission prompt is protected and cannot be automated; nothing was sent.",
            "Ask the person to handle the prompt directly.",
            true,
        ),
        StructuredDriverRefusal::PointerBusy => (
            "pointer_busy",
            "busy",
            "Pointer busy",
            "The pointer is currently busy; nothing was sent.",
            "Wait briefly and observe before retrying.",
            false,
        ),
        StructuredDriverRefusal::ConfirmationRequired => (
            "confirmation_required",
            "targetRefused",
            "Confirmation required",
            "This affirmative submission or sensitive action requires explicit user confirmation; nothing was sent.",
            "Ask the person to confirm or submit directly.",
            true,
        ),
    };
    let next_step = if refusal == StructuredDriverRefusal::PointerBusy {
        retry_after_ms.map_or_else(
            || format!("{message} {next}"),
            |ms| format!("{message} Wait {ms} ms and observe before retrying."),
        )
    } else {
        format!("{message} {next}")
    };
    let next_step = match said.filter(|s| !s.trim().is_empty()) {
        Some(s) => format!("{next_step} Driver said: {s}"),
        None => next_step,
    };
    NeedsYouGuidance {
        code,
        refused,
        detail: code,
        title,
        message,
        next_step,
        requires_human: human,
        retry_after_ms,
    }
}

pub fn to_screen_run_error(
    refusal: StructuredDriverRefusal,
    said: Option<&str>,
    retry_after_ms: Option<u64>,
) -> ScreenRunError {
    let guidance = guidance_for(refusal, said, retry_after_ms);
    let mut error = fail(guidance.code, guidance.next_step);
    error.refused = Some(guidance.refused);
    error.detail = Some(guidance.detail.into());
    error.recovery_action = Some(match refusal {
        StructuredDriverRefusal::PointerBusy => RecoveryAction::Retry,
        StructuredDriverRefusal::SavePanelRestricted
        | StructuredDriverRefusal::SecurityPrompt
        | StructuredDriverRefusal::ConfirmationRequired => RecoveryAction::AskUser,
    });
    error
}

pub fn static_app_error_text(code: &str) -> Option<(&'static str, &'static str)> {
    match code {
        "save_panel_restricted" => Some((
            "File dialog needs you",
            "The Open/Save panel refused this name, path or step; nothing was sent. Use a visible name and a plain folder path, or dismiss the panel with Escape and ask the person to choose the file.",
        )),
        "security_prompt" => Some((
            "Security prompt needs you",
            "This OS security or permission prompt is protected and cannot be automated; nothing was sent. Ask the person to handle it directly.",
        )),
        "elevated_window_restricted" => Some((
            "Elevated window restricted",
            "This window is running with elevated privileges (UIPI) and cannot be automated; nothing was sent. Ask the person to run it unelevated or handle this step directly.",
        )),
        "input_swallowed" => Some((
            "Windows swallowed the input",
            "Windows is swallowing synthesized input right now (a secure desktop, a lock screen or an elevated window in front); nothing was delivered. Ask the person to clear it, then observe again.",
        )),
        "window_not_responding" => Some((
            "The app is not responding",
            "Its window takes no messages, so it cannot be read or used right now; nothing was sent. Wait a few seconds, then observe again. If it still does not respond, tell the person that the app hangs.",
        )),
        "portal_consent_required" => Some((
            "Desktop portal consent required",
            "Wayland desktop portal consent is required or was denied; nothing was sent. Ask the person to approve the desktop portal prompt and do not retry in a loop.",
        )),
        "computer_use_driver_missing" => Some((
            "Computer use driver missing",
            "The local computer use driver is missing or blocked; nothing was sent. Ask the person to install or repair it in Settings > Computer use.",
        )),
        "computer_use_unavailable" => Some((
            "Computer use unavailable",
            "No interactive desktop session is available for computer use; nothing was sent. Run GOAT 2 in an interactive desktop session or use shell/browser tools.",
        )),
        "automation_not_allowed" => Some((
            "Automation permission required",
            "OS Automation permission for this app is not granted; nothing was sent. Ask the person to allow Automation in Privacy & Security.",
        )),
        "automation_pending" => Some((
            "Automation permission pending",
            "Waiting for the person to respond to the OS Automation permission prompt; nothing was sent.",
        )),
        "outside_manifest" => Some((
            "Outside computer use manifest",
            "This action or app is outside the current computer use manifest; nothing was sent. Request admission via computer_use.request if appropriate.",
        )),
        "driver_refused" => Some((
            "Driver refused step",
            "The driver refused this step before sending input. Do not treat this as an OS permission error: observe the window and try an alternative method (setValue/type, shortcut, menu, or another control).",
        )),
        "not_editable" => Some((
            "Target element is not editable",
            if cfg!(target_os = "macos") {
                "The target did not accept focus or is not editable; nothing was sent. Try background app.setValue(ref, text) first when AXTextArea/AXTextField supports AXValue, or click the input / use bringToFront() + click + type."
            } else {
                "The target did not accept focus or is not editable; nothing was sent. Try background app.setValue(ref, text) first when the control supports setValue, or click the input / use bringToFront() + click + type."
            },
        )),
        "action_unavailable" => Some((
            "Action unavailable on control",
            "This accessibility action is not supported on this control; nothing was sent. Observe available actions or use click, menu, or a keyboard shortcut.",
        )),
        "pointer_busy" => Some((
            "Pointer busy",
            "The pointer is currently busy; nothing was sent. Wait briefly and observe before retrying.",
        )),
        "private_mode" | "private" => Some((
            "Private mode",
            "Nothing was sent. Ask the person to leave private mode before continuing.",
        )),
        "app_excluded" => Some((
            "Application excluded from computer use",
            "This application is excluded from computer use by safety or denylist policy; nothing was sent. Ask the person to handle this step directly.",
        )),
        "self_ui_hard_excluded" => Some((
            "Part of GOAT that is never open to an agent",
            "Nothing was sent. Ask the person to do this step in GOAT.",
        )),
        "self_ui_lease_refused" => Some((
            "No valid lease on this GOAT window",
            "Nothing was sent. Use a GOAT tool for this step, or ask the person to do it in GOAT.",
        )),
        "confirmation_required" => Some((
            "Confirmation required",
            "This affirmative submission requires explicit user confirmation; nothing was sent. Ask the person to confirm directly.",
        )),
        "screenshot_required" => Some((
            "Screenshot required",
            "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
        )),
        "computer_use_crash_loop" => Some((
            "Computer use driver cooling down",
            "The computer use driver exited repeatedly without answering; wait briefly and observe the desktop again.",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod os_guidance_tests {
    use super::*;

    #[test]
    fn pass_through_guidance_splits_macos_windows_and_linux_cleanly() {
        let f = pass_through_guidance_for_os;
        let (mac, win, lin) = (
            f("background_unavailable", "macos"),
            f("background_unavailable", "windows"),
            f("background_unavailable", "linux"),
        );
        assert_eq!(mac.playbook, Some("multi-window-appkit"));
        assert_eq!((win.playbook, lin.playbook), (None, None));
        assert!(mac.next_step.contains("file panel or sheet"));
        assert!(win.next_step.contains("UIA") && win.next_step.contains("non-HMENU"));
        assert!(lin.next_step.contains("AT-SPI") && lin.next_step.contains("bringToFront()"));
        assert!(!win.next_step.contains("file panel or sheet"));
        let codes = [
            "background_unavailable",
            "window_not_key",
            "focused_window_mismatch",
            "panel_key_not_bound",
            "menu_path_unavailable",
            "option_not_found",
            "background_occluded",
            "stage_manager_thumbnail",
            "foreground_unavailable",
            "ambiguous_window_target",
            "not_editable",
            "unknown_future_refusal_code",
        ];
        for code in codes {
            for os in ["windows", "linux"] {
                let g = f(code, os);
                assert!(
                    !matches!(
                        g.playbook,
                        Some("multi-window-appkit" | "xpc-sheets-dialogs")
                    ),
                    "{code} {os}"
                );
                let bad = [
                    "Window menu",
                    "app.menu(['Window'",
                    "AXTextArea",
                    "AX element",
                    "Stage Manager",
                    "active sheet",
                ];
                assert!(
                    !bad.iter()
                        .any(|b| g.next_step.contains(b) || g.reason.contains(b)),
                    "{code} {os}"
                );
            }
        }
        let (mk, wk) = (f("window_not_key", "macos"), f("window_not_key", "windows"));
        assert!(mk.playbook == Some("multi-window-appkit") && mk.next_step.contains("Open/Save"));
        assert!(wk.playbook.is_none() && !wk.next_step.contains("Open/Save"));
        let cur = pass_through_guidance("background_unavailable").playbook;
        assert_eq!(cur.is_some(), cfg!(target_os = "macos"));
    }
}
