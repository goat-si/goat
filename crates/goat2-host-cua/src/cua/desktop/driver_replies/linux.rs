use super::*;

/// Normalized host refusal detail for Hyprland `>= 0.57` plugin ABI mismatches
/// (upstream emits `"linux-hyprland-plugin-abi"`, which contains hyphens disallowed by
/// `SafeRefusalCode::parse`).
pub(super) const HYPRLAND_PLUGIN_ABI_CODE: &str = "linux_hyprland_plugin_abi";

pub(super) fn is_hyprland_plugin_abi_code(code: &str) -> bool {
    matches!(
        code.trim(),
        "linux-hyprland-plugin-abi" | "linux_hyprland_plugin_abi"
    )
}

pub(super) fn is_hyprland_plugin_abi_text(text: &str) -> bool {
    text.contains("linux-hyprland-plugin-abi")
        || text.contains("linux_hyprland_plugin_abi")
        || text.contains("CWindow::getPID")
}

pub(super) fn is_hyprland_plugin_abi_prose(said: Option<&str>) -> bool {
    said.is_some_and(is_hyprland_plugin_abi_text)
}

pub(super) const LINUX_WRAPPED_REASONS: &[&str] = &[
    // The compositor waits for the person to approve agent input (driver tier: security).
    "permission_required",
    "pending_operator_approval",
    // The app is not on an agent seat (XWayland, unattested or unbound client).
    "client_not_bound",
    "client_xwayland",
    "client_unattested",
    // Another call holds the input lane.
    "lane_busy",
    "primary_target_busy",
    // The compositor's agent input plugin went away.
    "plugin_disabled",
    "plugin_shutdown",
    "generation_exhausted",
    // The desktop or the target changed since it was observed.
    "desktop_changed",
    "stale_target",
    "target_changed",
];

/// The real cause of a pinned Linux driver refusal the driver wrapped in `background_unavailable` /
/// `foreground_unavailable`: a locked Hyprland session or a display in DPMS standby
/// (wayland/hyprland_input.rs `explain_session_unavailable`), a `/dev/uinput` it cannot open
/// (`cause`, tools/impl_.rs `input_error_result`), or a compositor code in `reason`.
pub(super) fn linux_lifted_code(structured: Option<&Map<String, Value>>) -> Option<&'static str> {
    let code = refusal_code(structured)?;
    if is_hyprland_plugin_abi_code(code) {
        return Some(HYPRLAND_PLUGIN_ABI_CODE);
    }
    if !matches!(code, "background_unavailable" | "foreground_unavailable") {
        return None;
    }
    let unavailable = string(get(structured, "unavailable"));
    if get(structured, "session_locked") == Some(&Value::Bool(true))
        || unavailable == Some("session_locked")
    {
        return Some("screen_locked");
    }
    if get(structured, "display_asleep") == Some(&Value::Bool(true))
        || unavailable == Some("compositor_dpms_off")
    {
        return Some("compositor_dpms_off");
    }
    if string(get(structured, "cause")) == Some("uinput_unavailable") {
        return Some("uinput_unavailable");
    }
    if string(get(structured, "cause")).is_some_and(is_hyprland_plugin_abi_code)
        || string(get(structured, "reason")).is_some_and(is_hyprland_plugin_abi_text)
        || string(get(structured, "detail")).is_some_and(is_hyprland_plugin_abi_text)
    {
        return Some(HYPRLAND_PLUGIN_ABI_CODE);
    }
    let reason = string(get(structured, "reason"))?;
    LINUX_WRAPPED_REASONS.iter().copied().find(|r| *r == reason)
}

/// Typed answer for a refused (nothing sent) pinned Linux driver refusal whose real cause
/// [linux_lifted_code] found. The driver's own words name only the wrapper, so GOAT's are used.
pub(super) fn classify_linux_lifted_refusal(
    lifted: &'static str,
    structured: Option<&Map<String, Value>>,
) -> ScreenRunError {
    let (code, message, refused, recovery) = match lifted {
        "screen_locked" => (
            "screen_locked",
            "The desktop session is locked, so input is refused until the person unlocks it; nothing was sent. Ask the person to unlock the screen, then observe again.",
            "screenLocked",
            RecoveryAction::AskUser,
        ),
        "permission_required" | "pending_operator_approval" => (
            "permission_required",
            "The compositor is waiting for the person to approve agent input for this app; nothing was sent. Ask the person to approve it on the desktop, then observe again. Do not retry in a loop.",
            "permissionsPending",
            RecoveryAction::AskUser,
        ),
        "compositor_dpms_off" => (
            "unsupported",
            "The display is powered off (DPMS standby), so desktop input is refused until it is on; nothing was sent. Use accessibility actions (element numbers, setValue, menu) or ask the person to wake the display.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "uinput_unavailable" => (
            "unsupported",
            "Background input needs a writable /dev/uinput, which this session does not offer; nothing was sent. Use element numbers (accessibility actions) or request foreground control.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "client_not_bound" | "client_xwayland" | "client_unattested" => (
            "unsupported",
            "This app does not take background pointer or key input on the compositor's agent seats; nothing was sent. Use element numbers (accessibility actions), the browser tools for a web page, or request foreground control.",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "lane_busy" | "primary_target_busy" => (
            "unavailable",
            "Another call is using this app's input lane; nothing was sent. Wait a moment, observe again, then act.",
            "busy",
            RecoveryAction::Retry,
        ),
        "plugin_disabled" | "plugin_shutdown" | "generation_exhausted" => (
            "unavailable",
            "The compositor's agent input plugin is off or restarting; nothing was sent. Use element numbers (accessibility actions) or request foreground control.",
            "helperUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        "linux_hyprland_plugin_abi" => (
            "unsupported",
            "The Hyprland agent input plugin is incompatible with Hyprland >= 0.57 (linux-hyprland-plugin-abi: legacy CWindow::getPID vs window->backend().pid()); nothing was sent. Rebuild the Hyprland plugin against Hyprland >= 0.57 (window->backend().pid()), or use AT-SPI element actions (app.observe()) or app.bringToFront().",
            "backgroundUnavailable",
            RecoveryAction::UseDifferentTool,
        ),
        _ => (
            "stale_reference",
            "The desktop or the target changed since it was observed; nothing was sent. Observe again and act on the new state.",
            "staleElement",
            RecoveryAction::UseDifferentTool,
        ),
    };
    let mut error = with_refusal(fail(code, message), structured);
    error.refused = Some(refused);
    error.detail = Some(lifted.to_owned());
    error.recovery_action = Some(recovery);
    error
}

/// The pinned Linux driver's portal refusals carry no code, only these fixed words
/// (platform-linux wayland/portal_screenshot.rs `refusal`, wayland/portal_screencast.rs
/// `ConsentRefused`): the person denied or never answered the desktop portal's consent prompt.
pub(super) const LINUX_PORTAL_DENIAL_TEXTS: &[&str] = &[
    "xdg-desktop-portal Screenshot denied",
    "xdg-desktop-portal Screenshot not granted",
    "portal ScreenCast start was refused",
    "portal ScreenCast consent was not granted",
];

pub(super) fn is_linux_portal_denial(said: Option<&str>) -> bool {
    said.is_some_and(|text| LINUX_PORTAL_DENIAL_TEXTS.iter().any(|t| text.contains(t)))
}

/// Extracts an optional `retry_after_ms` hint from a driver reply envelope.
pub fn driver_retry_after_ms(reply: &Value) -> Option<u64> {
    let structured = driver_payload(reply);
    get(object(get(structured, "refusal")), "retry_after_ms")
        .and_then(Value::as_u64)
        .or_else(|| get(structured, "retry_after_ms").and_then(Value::as_u64))
}

pub fn driver_error(
    reply: &Value,
    tool: Option<&str>,
    args: Option<&Value>,
) -> Option<ScreenRunError> {
    let mut error = classify_driver_error(reply, tool, args)?;
    let payload = driver_payload(reply);
    let effect = string(get(payload, "effect"));
    let raw_action = raw_recovery_action(payload);
    let lifted = linux_lifted_code(payload);
    let code = lifted
        .or_else(|| refusal_code(payload))
        .or(Some(error.code));
    // A Tier 1 cause GOAT lifted out of a background refusal keeps GOAT's recovery: the driver's
    // own recovery_action describes the wrapper ("try another route"), not a locked session.
    let lifted_hard_block = lifted.is_some_and(|c| {
        crate::cua::refusal_routing::classify_refusal_tier(Some(c), error.code)
            == crate::cua::refusal_routing::RefusalTier::HardBlock
    });
    if raw_action.is_some() || error.recovery_action.is_some() {
        let possible_commit =
            error.effect_started || driver_outcome_safety(tool, reply, args).possible_commit;
        let chosen = if lifted_hard_block {
            error.recovery_action.or(raw_action)
        } else {
            raw_action.or(error.recovery_action)
        };
        error.recovery_action = Some(clamp_recovery_action(effect, possible_commit, chosen, code));
    }
    let evidence = driver_evidence(payload);
    if !evidence.is_empty() {
        error.evidence = evidence;
    }
    Some(error)
}

pub fn driver_failure_next_step(
    reply: &Value,
    error: &ScreenRunError,
    possible_commit: bool,
) -> String {
    let code = refusal_code(driver_payload(reply));
    // replaceWithTerminal(error).reason: an error whose code is a terminal reason.
    let terminal = matches!(error.code, "stopped_by_person" | "screen_locked");
    if possible_commit
        && !terminal
        && matches!(code, Some("desktop_busy" | "desktop_lease_unavailable"))
    {
        "Earlier input may have landed. Observe before acting; never resend it.".to_owned()
    } else {
        error.next_step.clone()
    }
}

pub(super) const BACKGROUND_CONTAINMENT_CODES: &[&str] = &[
    "sheet_or_modal_on_target_window",
    "foreign_overlay_above_granted",
    "hit_test_foreign_pid",
    "focused_window_mismatch",
    "focused_element_foreign_pid",
    "focused_element_not_at_point",
    "mouse_containment_unverifiable",
    "keyboard_containment_unverifiable",
    "off_space_containment_unverifiable",
    // Windows/macOS/Linux: another window covers the point a synthesized pointer event would hit
    // (foreground) or the background route found the target covered or in the Stage Manager strip.
    "window_occluded",
    "window_stack_occluded",
    "background_occluded",
    "stage_manager_thumbnail",
    // Linux: another app's window covers the point (MPX pointer), or a background chord would
    // reach the window instead of the window manager.
    "target_occluded",
    "wm_chord_unavailable",
];
/// Windows UIPI: the target runs at a higher integrity level or elevated, so Windows would drop
/// the input without an error. The pinned driver refuses with `target_elevated` (its integrity
/// preflight), `input_preflight_failed` (a token it could not read, fail-closed) or
/// `background_uipi_blocked` (the background route); older drivers used the `uipi_*` names.
pub(crate) const UIPI_REFUSAL_CODES: &[&str] = &[
    "uipi_blocked",
    "uipi_elevation_mismatch",
    "elevated_window",
    "target_elevated",
    "input_preflight_failed",
    "background_uipi_blocked",
];
pub(super) const IDENTITY_REFUSAL_CODES: &[&str] = &[
    "identity_not_unique",
    "identity_unproven",
    "ambiguous_target",
];
pub(super) const SECURE_INPUT_REFUSAL_CODES: &[&str] = &[
    "secure_input_active",
    "secure_field",
    "password_field_protected",
];
pub(super) const USER_TYPING_REFUSAL_CODES: &[&str] = &[
    "user_interacting",
    "user_actively_typing",
    "recent_hid_keydown_would_misdirect",
    "foreground_user_active",
];

pub(super) fn said_or(said: &Option<String>, default: &str) -> String {
    said.clone().unwrap_or_else(|| default.to_owned())
}
/// fail(code, said): v1's default parameter takes over when said is undefined.
pub(super) fn fail_said(code: &'static str, said: &Option<String>) -> ScreenRunError {
    fail(code, said_or(said, OBSERVE_AND_RETRY))
}
