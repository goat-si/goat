use super::*;

pub(super) fn classify_pre_dispatch_refusal_code(
    code: Option<&str>,
    said: &Option<String>,
    structured: Option<&Map<String, Value>>,
) -> Option<ScreenRunError> {
    let code = code?;
    if let Some(kind) = crate::cua::refusal_routing::classify_driver_refusal_code(code) {
        let retry = get(object(get(structured, "refusal")), "retry_after_ms")
            .and_then(Value::as_u64)
            .or_else(|| get(structured, "retry_after_ms").and_then(Value::as_u64));
        let mut error = with_refusal(
            crate::cua::refusal_routing::to_screen_run_error(kind, said.as_deref(), retry),
            structured,
        );
        let guidance = crate::cua::refusal_routing::guidance_for(kind, None, retry);
        error.refused = Some(guidance.refused);
        error.detail = Some(guidance.detail.into());
        // A save_panel_restricted refusal names which panel rule fired; that token is the detail.
        if let Some(sub) =
            crate::cua::save_panel_refusal::save_panel_sub_reason(Some(code), structured)
        {
            if let Some((message, next)) =
                crate::cua::save_panel_refusal::save_panel_sub_reason_text(sub.as_str())
            {
                error.next_step = format!("{message} {next}");
            }
            error.detail = Some(sub.into_string());
        }
        return Some(error);
    }
    let refused = |error: ScreenRunError, refused: &'static str| {
        let mut error = with_refusal(error, structured);
        error.refused = Some(refused);
        error
    };
    if SECURE_INPUT_REFUSAL_CODES.contains(&code) {
        return Some(refused(
            fail(
                "private",
                said_or(
                    said,
                    "A secure field or secure input mode is active; nothing was sent. Wait until secure input ends before continuing.",
                ),
            ),
            "privateMode",
        ));
    }
    if code == "titlebar_would_raise_window" {
        return Some(refused(
            fail(
                "unsupported",
                said_or(
                    said,
                    "Clicking the title bar in background mode would raise the window; nothing was sent. Use another control or request foreground control.",
                ),
            ),
            "backgroundUnavailable",
        ));
    }
    if BACKGROUND_CONTAINMENT_CODES.contains(&code) {
        let mut error = refused(
            fail(
                "unsupported",
                said_or(
                    said,
                    "Background containment or target focus could not be verified; nothing was sent. Observe again, target an unobstructed control, or request foreground control.",
                ),
            ),
            "backgroundUnavailable",
        );
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if IDENTITY_REFUSAL_CODES.contains(&code) {
        return Some(refused(
            fail(
                "stale_reference",
                said_or(
                    said,
                    "Target identity could not be uniquely verified; nothing was sent. Observe again and pick an unambiguous element.",
                ),
            ),
            "staleElement",
        ));
    }
    if code == "lock_timeout" {
        return Some(refused(
            fail(
                "unavailable",
                said_or(
                    said,
                    "The desktop driver lock timed out before sending input; nothing was sent. Wait a moment and retry.",
                ),
            ),
            "helperUnavailable",
        ));
    }
    if code == "screenshot_required" {
        let mut error = refused(
            fail(
                "screenshot_required",
                said_or(
                    said,
                    "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
                ),
            ),
            "staleElement",
        );
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "accessibility_denied"
            | "screen_recording_denied"
            | "automation_denied"
            | "automation_not_allowed"
            | "automation_pending"
    ) {
        let mut error = refused(
            fail(
                "permission_denied",
                said_or(
                    said,
                    "OS accessibility, screen recording, or automation permission is missing; ask the person to grant it.",
                ),
            ),
            if code == "automation_pending" {
                "permissionsPending"
            } else {
                "permissionsNotGranted"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if matches!(code, "computer_denylist_refused" | "hard_denied_app") {
        let mut error = refused(
            fail(
                "app_excluded",
                said_or(
                    said,
                    "This application is excluded from computer use by safety or denylist policy; nothing was sent. Ask the person to handle this step directly.",
                ),
            ),
            "appNotAllowed",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if is_hyprland_plugin_abi_code(code) {
        return Some(classify_linux_lifted_refusal(
            HYPRLAND_PLUGIN_ABI_CODE,
            structured,
        ));
    }
    if UIPI_REFUSAL_CODES.contains(&code) {
        let mut error = refused(
            fail(
                "elevated_window_restricted",
                said_or(
                    said,
                    "Target window runs with elevated privileges (UIPI) and cannot be automated; nothing was sent. Ask the person to run it unelevated or handle this step directly.",
                ),
            ),
            "appNotAllowed",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if code == "sendinput_swallowed" {
        // Windows swallows synthesized input only across a boundary GOAT may not cross (a secure
        // desktop, a lock, an elevated foreground window), and the driver refuses before injecting
        // anything. Retrying cannot help, and it must never read as a delivered action.
        let mut error = refused(
            fail(
                "input_swallowed",
                said_or(
                    said,
                    "Windows is swallowing synthesized input right now (a secure desktop, a lock screen or an elevated window in front); nothing was delivered. Ask the person to clear it, then observe again.",
                ),
            ),
            "appNotAllowed",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if code == "capture_excluded" {
        // The window keeps itself out of captures (display affinity) or is minimized: a screenshot
        // would be black, so the driver refuses instead of returning empty pixels.
        let mut error = refused(
            fail(
                "capture_excluded",
                said_or(
                    said,
                    "This window keeps its contents out of screen captures, so a screenshot would be black; nothing was sent. Use the accessibility tree (observe) instead, or bring a minimized window to the front.",
                ),
            ),
            "targetRefused",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "session_0"
            | "non_interactive_session"
            | "display_unavailable"
            | "no_display"
            | "xdg_runtime_dir_invalid"
            | "dbus_session_unavailable"
            | "wayland_session_unsupported"
            | "wayland_backend_disabled"
    ) {
        let mut error = refused(
            fail(
                "computer_use_unavailable",
                said_or(
                    said,
                    "No interactive desktop session is available for computer use; nothing was sent.",
                ),
            ),
            "helperUnavailable",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::Stop);
        return Some(error);
    }
    if matches!(
        code,
        "uia_helper_missing" | "smart_app_control" | "driver_missing"
    ) {
        let mut error = refused(
            fail(
                "computer_use_driver_missing",
                said_or(
                    said,
                    "The local computer use driver is missing or blocked; nothing was sent. Open Settings > Computer use to install or repair it.",
                ),
            ),
            "helperUnavailable",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if matches!(
        code,
        "wayland_portal_denied" | "wayland_portal_cancelled" | "portal_consent_required"
    ) {
        let mut error = refused(
            fail(
                "portal_consent_required",
                said_or(
                    said,
                    "Desktop portal consent is required for screen capture or input; nothing was sent. Ask the person to approve the prompt and do not retry in a loop.",
                ),
            ),
            "permissionsNotGranted",
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::AskUser);
        return Some(error);
    }
    if matches!(
        code,
        "invalid_arguments"
            | "invalid_action_target"
            | "window_id_required"
            | "point_outside_window"
            | "point_outside_desktop"
            | "capture_coordinate_invalid"
            | "capture_id_invalid"
    ) {
        let mut error = refused(fail_said("invalid_argument", said), "invalidRequest");
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if matches!(
        code,
        "stale_element_token"
            | "stale_geometry"
            | "stale_snapshot"
            | "stale_observation"
            | "inter_field_fresh_view_blocked"
    ) {
        let mut error = refused(fail_said("stale_reference", said), "staleElement");
        if error.detail.is_none() {
            error.detail = Some(code.to_owned());
        }
        return Some(error);
    }
    if code == "not_editable" {
        let mut error = refused(
            fail(
                "not_editable",
                said_or(
                    said,
                    "Target element is not editable or did not confirm focus; nothing was sent.",
                ),
            ),
            "targetRefused",
        );
        error.detail = Some("not_editable".to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "popup_keyboard_grab" | "modified_pointer_unavailable" | "uinput_unavailable"
    ) {
        // Pinned Linux driver refusals before any input: an open popup's keyboard grab would drop
        // the keys, a Wayland pointer route cannot hold modifiers through a drag, and the
        // focus-free input device (/dev/uinput) could not be opened.
        let default = match code {
            "popup_keyboard_grab" => {
                "An open popup holds the keyboard, so keys would be lost; nothing was sent. Dismiss the popup or click its item by element number, then retry."
            }
            "modified_pointer_unavailable" => {
                "This desktop's pointer route cannot hold a modifier key through a drag; nothing was sent. Use an unmodified drag, a menu, or a keyboard shortcut."
            }
            _ => {
                "Background input needs a writable /dev/uinput, which this session does not offer; nothing was sent. Use element numbers (accessibility actions) or request foreground control."
            }
        };
        let mut error = refused(
            fail("unsupported", said_or(said, default)),
            if code == "popup_keyboard_grab" {
                "targetRefused"
            } else {
                "unsupported"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "select_menu_would_raise_window"
            | "action_unavailable"
            | "control_unsupported"
            | "atspi_unavailable"
            | "atspi_disabled"
            | "input_delivery_unavailable"
    ) {
        let mut error = refused(
            fail_said("unsupported", said),
            if code == "select_menu_would_raise_window" {
                "backgroundUnavailable"
            } else {
                "unsupported"
            },
        );
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(RecoveryAction::UseDifferentTool);
        return Some(error);
    }
    if matches!(
        code,
        "no_compositor"
            | "x11_window_unredirected"
            | "input_busy"
            | "window_moving"
            | "hit_test_unstable"
            | "temporary_unavailable"
            | "session_cleanup_pending"
    ) {
        let mut error = refused(fail_said("unavailable", said), "busy");
        error.detail = Some(code.to_owned());
        error.recovery_action = Some(
            if matches!(code, "no_compositor" | "x11_window_unredirected") {
                RecoveryAction::UseDifferentTool
            } else {
                RecoveryAction::Retry
            },
        );
        return Some(error);
    }
    if matches!(
        code,
        "aborted_by_user"
            | "input_cancelled"
            | "session_revoked"
            | "unauthorized_peer"
            | "lease_root_unavailable"
    ) {
        let is_user_stop = matches!(code, "aborted_by_user" | "input_cancelled");
        let mut error = refused(
            fail(
                if is_user_stop {
                    "stopped_by_person"
                } else {
                    "unavailable"
                },
                said_or(
                    said,
                    "The computer use session ended or was revoked; do not retry unchanged.",
                ),
            ),
            if is_user_stop {
                "userStoppedSession"
            } else {
                "helperUnavailable"
            },
        );
        if error.detail.is_none() && code == "input_cancelled" {
            error.detail = Some("input_cancelled".to_owned());
        }
        error.recovery_action = Some(RecoveryAction::Stop);
        return Some(error);
    }
    None
}
