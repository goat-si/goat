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
    // A protected vault or one-time-code app (password managers, authenticators, wallets).
    "hard_denied_app",
    "blocked_url",
    "private",
    "private_mode",
    "secure_input_active",
    "secure_field",
    "security_prompt",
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

/// Host-cataloged static hint, playbook slug, and safe fallback guidance for Tier 2 refusals.
/// Never returns `RecoveryAction::Stop` or `RecoveryAction::AskUser` for Tier 2 codes.
pub fn pass_through_guidance(code: &str) -> PassThroughGuidance {
    match code.trim().to_ascii_lowercase().as_str() {
        // The app's menus and keys need its key window too (a background `app.menu` refuses with
        // this same code), so the recovery brings the app forward or moves to another window.
        "window_not_key" | "focused_window_mismatch" => PassThroughGuidance {
            reason: "Target window is not the app's key window; nothing was sent.",
            next_step: "Menus and keys also need the key window, so do not retry app.menu or keys on this window from the background. Call await app.bringToFront(), retry the step, then await app.endForeground(). Without foreground approval, bind a window from candidateWindows or screen.discover() with screen.app({ bundleId, windowId }), or act by element number or setValue.",
            next_call: Some("await app.bringToFront()"),
            playbook: Some("multi-window-appkit"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "input_busy"
        | "desktop_busy"
        | "desktop_lease_unavailable"
        | "lock_timeout"
        | "window_moving"
        | "hit_test_unstable"
        | "temporary_unavailable"
        | "session_cleanup_pending" => PassThroughGuidance {
            reason: "Desktop input was momentarily busy; nothing was sent.",
            next_step: "Wait briefly (or retryAfterMs if given), re-observe, and retry the step.",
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
            next_step: "Try background app.setValue(ref, text) first (zero focus steal) when AXTextArea/AXTextField supports AXValue, then verify via observe(); otherwise click the input or use bringToFront() + click + type.",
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
            playbook: Some("multi-window-appkit"),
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
        "background_unavailable"
        | "background_occluded"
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
        | "window_occluded" => PassThroughGuidance {
            reason: "Background delivery was refused for this control or window state; nothing was sent.",
            next_step: "Re-observe and switch route: use an AX element number, setValue, menu(), Window menu focus, or another unobstructed control.",
            next_call: Some("await app.observe()"),
            playbook: Some("multi-window-appkit"),
            recovery_action: RecoveryAction::UseDifferentTool,
        },
        "foreground_unavailable" => PassThroughGuidance {
            reason: "The window could not be brought to the front; nothing was sent.",
            next_step: "Re-observe or switch window via app.menu(['Window', title]) and continue.",
            next_call: Some("await app.observe()"),
            playbook: Some("multi-window-appkit"),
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
            playbook: Some("multi-window-appkit"),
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
        _ => PassThroughGuidance {
            reason: "The driver refused this step before input was sent.",
            next_step: "Re-observe and continue with an alternative route (Window menu, setValue/type, menu/hotkey, or another control).",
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
        "window_not_key" | "focused_window_mismatch"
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
            | "lane_busy"
            | "primary_target_busy",
        ) => RecoveryAction::Retry,
        Some(
            "save_panel_restricted"
            | "security_prompt"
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
            | "private_mode"
            | "private"
            | "screen_locked",
        ) => RecoveryAction::AskUser,
        Some(
            "stopped_by_person"
            | "aborted_by_user"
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
            "The target did not accept focus or is not editable; nothing was sent. Try background app.setValue(ref, text) first when AXTextArea/AXTextField supports AXValue, or click the input / use bringToFront() + click + type.",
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
mod tests {
    use super::*;
    #[test]
    fn aliases_and_guidance() {
        for code in [
            "security_prompt",
            "security_prompt_protected",
            "os_security_prompt",
            "os_permission_prompt_requires_trusted_host",
        ] {
            assert_eq!(
                classify_driver_refusal_code(code),
                Some(StructuredDriverRefusal::SecurityPrompt)
            );
        }
        for code in ["pointer_busy", "POINTER_BUSY", "desktop_pointer_busy"] {
            assert_eq!(
                classify_driver_refusal_code(code),
                Some(StructuredDriverRefusal::PointerBusy)
            );
        }
        assert_eq!(classify_driver_refusal_code("other"), None);
        for (code, human) in [
            ("save_panel_restricted", true),
            ("security_prompt", true),
            ("pointer_busy", false),
        ] {
            let r = classify_driver_refusal_code(code).unwrap();
            let g = guidance_for(r, None, Some(250));
            assert_eq!(g.code, code);
            assert_eq!(g.requires_human, human);
            assert!(g.next_step.contains("nothing was sent"));
            let e = to_screen_run_error(r, None, None);
            assert!(!e.effect_started);
            assert_eq!(e.refused, Some(g.refused));
            assert_eq!(e.detail.as_deref(), Some(code));
            assert!(static_app_error_text(code).is_some());
        }
        assert!(
            guidance_for(StructuredDriverRefusal::PointerBusy, None, Some(250))
                .next_step
                .contains("250 ms")
        );
        assert_eq!(
            static_app_error_text("private"),
            static_app_error_text("private_mode")
        );
    }

    #[test]
    fn recovery_action_hard_clamp_never_retries_uncertain_or_partial_outcomes() {
        for effect in [
            Some("partial"),
            Some("unverifiable"),
            Some("suspected_noop"),
            Some("no_drop"),
            Some("not_applied"),
            Some("unknown"),
        ] {
            for raw in [
                None,
                Some(RecoveryAction::Retry),
                Some(RecoveryAction::AskUser),
                Some(RecoveryAction::UseDifferentTool),
                Some(RecoveryAction::Stop),
            ] {
                assert_eq!(
                    clamp_recovery_action(effect, false, raw, Some("desktop_busy")),
                    RecoveryAction::UseDifferentTool,
                    "effect={effect:?} raw={raw:?} must unconditionally clamp to use_different_tool"
                );
            }
        }
        assert_eq!(
            clamp_recovery_action(
                Some("refused"),
                true,
                Some(RecoveryAction::Retry),
                Some("pointer_busy"),
            ),
            RecoveryAction::UseDifferentTool,
            "effect_started=true must never return retry"
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("desktop_busy")),
            RecoveryAction::Retry
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("confirmation_required")),
            RecoveryAction::AskUser
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("aborted_by_user")),
            RecoveryAction::Stop
        );
        assert_eq!(
            clamp_recovery_action(Some("refused"), false, None, Some("screenshot_required")),
            RecoveryAction::UseDifferentTool
        );
    }

    #[test]
    fn two_tier_classification_matrix_and_os_neutral_save_panel() {
        for tier2 in [
            "future_unknown_code_xyz",
            "input_busy",
            "window_not_key",
            "menu_path_unavailable",
            "action_unavailable",
            "element_disabled",
            "not_editable",
            "ax_timeout",
            "save_panel_restricted",
            "pointer_busy",
            "background_unavailable",
            "atspi_unavailable",
            "no_compositor",
        ] {
            assert_eq!(
                classify_refusal_tier(Some(tier2), "driver_refused"),
                RefusalTier::PassThrough,
                "{tier2} must be Tier 2 PassThrough"
            );
            let guidance = pass_through_guidance(tier2);
            assert!(
                matches!(
                    guidance.recovery_action,
                    RecoveryAction::Retry | RecoveryAction::UseDifferentTool
                ),
                "Tier 2 {tier2} must never return Stop/AskUser"
            );
        }
        for tier1 in [
            "accessibility_denied",
            "screen_recording_denied",
            "automation_denied",
            "permission_denied",
            "stopped_by_person",
            "screen_locked",
            "secure_field",
            "security_prompt",
            "app_excluded",
            "confirmation_required",
            "uac_prompt",
            "uipi_blocked",
            "session_0",
            "wayland_portal_denied",
            "plan_mode_read_only",
            "chat_send_requires_flag",
            "clipboard_paste_blocked",
            "hard_denied_app",
            "HARD_DENIED_APP",
        ] {
            assert_eq!(
                classify_refusal_tier(Some(tier1), tier1),
                RefusalTier::HardBlock,
                "{tier1} must be Tier 1 HardBlock"
            );
        }
        let save_guidance = guidance_for(StructuredDriverRefusal::SavePanelRestricted, None, None);
        assert!(
            !save_guidance.message.contains("macOS"),
            "save_panel_restricted message must be OS-neutral: {}",
            save_guidance.message
        );
        let (_, save_static_next) = static_app_error_text("save_panel_restricted").unwrap();
        assert!(!save_static_next.contains("macOS"));
        assert!(save_static_next.contains("Open/Save"));

        assert_eq!(
            project_safe_next_call(
                serde_json::json!({"next_call": {"tool": "get_window_state", "arguments": {"pid": 1}}})
                    .as_object()
            ),
            Some("await app.observe()")
        );
        assert_eq!(
            project_safe_next_call(
                serde_json::json!({"next_call": {"tool": "type_text", "arguments": {"text": "secret"}}})
                    .as_object()
            ),
            None
        );
    }

    #[test]
    fn session_ended_routes_to_retry_not_stop_while_session_revoked_stays_stop() {
        for dead_code in [
            "session_ended",
            "session_not_started",
            "session_unavailable",
        ] {
            assert_eq!(
                classify_refusal_tier(Some(dead_code), "unavailable"),
                RefusalTier::PassThrough,
                "{dead_code} must be Tier 2 PassThrough"
            );
            assert_eq!(
                recovery_action_for_refusal_code(Some(dead_code)),
                RecoveryAction::Retry,
                "DF-704: recoverable {dead_code} must route to Retry, not Stop"
            );
            assert_eq!(
                pass_through_guidance(dead_code).recovery_action,
                RecoveryAction::Retry,
                "DF-704: pass_through_guidance({dead_code}) must suggest Retry"
            );
        }
        assert_eq!(
            classify_refusal_tier(Some("session_revoked"), "unavailable"),
            RefusalTier::HardBlock,
            "session_revoked must remain Tier 1 HardBlock"
        );
        assert_eq!(
            recovery_action_for_refusal_code(Some("session_revoked")),
            RecoveryAction::Stop,
            "session_revoked must remain Stop"
        );
    }

    #[test]
    fn ambiguous_window_target_routes_to_discover_with_multi_window_playbook() {
        assert_eq!(
            classify_refusal_tier(Some("ambiguous_window_target"), "refused"),
            RefusalTier::PassThrough
        );
        let guidance = pass_through_guidance("ambiguous_window_target");
        assert_eq!(guidance.next_call, Some("await screen.discover()"));
        assert_eq!(guidance.playbook, Some("multi-window-appkit"));
        assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
        assert!(guidance.next_step.contains("windowId"));
    }

    #[test]
    fn element_not_actionable_rows_switch_route_and_never_retry() {
        assert_eq!(
            classify_refusal_tier(Some("element_not_actionable"), "driver_refused"),
            RefusalTier::PassThrough
        );
        let guidance = pass_through_guidance("element_not_actionable");
        assert_eq!(guidance.recovery_action, RecoveryAction::UseDifferentTool);
        assert_ne!(guidance, pass_through_guidance("future_unknown_code_xyz"));
        assert!(guidance.next_step.contains("Do not retry"));
        assert!(guidance.next_step.contains("Select All"));
        assert_eq!(
            recovery_action_for_refusal_code(Some("element_not_actionable")),
            RecoveryAction::UseDifferentTool
        );
    }
}
