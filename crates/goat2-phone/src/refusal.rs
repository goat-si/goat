//! Refusal codes, transient busy classification, and deterministic recovery playbook hints
//! for the phone sidecar and host engine.

/// The canonical code of a secure-target refusal, or `None` for any other code.
pub fn secure_fill_refusal_code(code: &str) -> Option<&'static str> {
    match code {
        "secure_target_required" => Some("secure_target_required"),
        "target_not_secure_field" => Some("target_not_secure_field"),
        "keypad_target_required" => Some("keypad_target_required"),
        "no_secure_target_detected" => Some("no_secure_target_detected"),
        _ => None,
    }
}

/// Canonical busy code. Only read-only RPCs may treat accessibility_busy as unsent.
pub fn transient_busy_code(code: &str) -> Option<&'static str> {
    normalized_busy_code(&code.trim().to_ascii_lowercase())
}

pub(crate) fn normalized_busy_code(code: &str) -> Option<&'static str> {
    match code {
        "uiautomation_busy" => Some("uiautomation_busy"),
        "accessibility_busy" => Some("accessibility_busy"),
        "device_busy" => Some("device_busy"),
        "driver_busy" => Some("driver_busy"),
        "input_busy" => Some("input_busy"),
        "input_injector_busy" => Some("input_injector_busy"),
        "busy" => Some("device_busy"),
        _ => None,
    }
}

/// Identifies busy codes. The RPC mapper determines whether input could have been sent.
pub fn is_transient_busy_code(code: &str) -> bool {
    transient_busy_code(code).is_some()
}

/// Canonical code for sensitive-surface leak refusals raised by host guards.
pub fn sensitive_surface_refusal_code(code: &str) -> Option<&'static str> {
    match code {
        "sensitive_window_visible" => Some("sensitive_window_visible"),
        "recents_sensitive_preview" => Some("recents_sensitive_preview"),
        "sensitive_notification_shade" => Some("sensitive_notification_shade"),
        "secure_overlay_detected" => Some("secure_overlay_detected"),
        "surface_metadata_invalid" => Some("surface_metadata_invalid"),
        _ => None,
    }
}

/// Allowlisted structured subcode that `agent-iphone` may embed inside a `policy_denied` receipt's
/// `detail.code` or `"policy denied (<code>): ..."` error prefix.
///
/// Requires an explicit `detail.code` or the exact `"policy denied (<code>)"` prefix so untrusted
/// UI text inside another error message can never spoof a refusal code.
pub fn extract_embedded_policy_subcode(detail: &serde_json::Value) -> Option<&'static str> {
    let allowlisted = |raw: &str| match raw.trim().to_ascii_lowercase().as_str() {
        "window_offscreen_transition" => Some("window_offscreen_transition"),
        "window_not_ready" => Some("window_not_ready"),
        "uiautomation_connect_failed" => Some("uiautomation_connect_failed"),
        "uiautomation_busy" => Some("uiautomation_busy"),
        "accessibility_busy" => Some("accessibility_busy"),
        "secure_field_requires_fill_secret" => Some("secure_field_requires_fill_secret"),
        "secure_element_blocked" => Some("secure_element_blocked"),
        "secure_screen_detected" => Some("secure_screen_detected"),
        "secure_screen_active" => Some("secure_screen_active"),
        "secure_overlay_detected" => Some("secure_overlay_detected"),
        "privacy_curtain_active" => Some("privacy_curtain_active"),
        "device_locked" => Some("device_locked"),
        "device_lock_state_unknown" => Some("device_lock_state_unknown"),
        "hard_denied_app" => Some("hard_denied_app"),
        "blocked_bundle" => Some("blocked_bundle"),
        "control_disabled" => Some("control_disabled"),
        "foreground_changed" => Some("foreground_changed"),
        "foreground_app_unknown" => Some("foreground_app_unknown"),
        "foreground_unknown" => Some("foreground_unknown"),
        "app_unresponsive" => Some("app_unresponsive"),
        "sensitive_window_visible" => Some("sensitive_window_visible"),
        "recents_sensitive_preview" => Some("recents_sensitive_preview"),
        "sensitive_notification_shade" => Some("sensitive_notification_shade"),
        "surface_metadata_invalid" => Some("surface_metadata_invalid"),
        "ddi_not_mounted" => Some("ddi_not_mounted"),
        "screen_not_readable" => Some("screen_not_readable"),
        "operator_only" => Some("operator_only"),
        "active_call_in_progress" => Some("active_call_in_progress"),
        "incoming_call_active" => Some("incoming_call_active"),
        "target_covered" => Some("target_covered"),
        "target_disabled" => Some("target_disabled"),
        "target_obscured_by_ime" => Some("target_obscured_by_ime"),
        "stale_observation" => Some("stale_observation"),
        "stale_snapshot" => Some("stale_snapshot"),
        "element_not_found" => Some("element_not_found"),
        "paste_permission_prompt_detected" => Some("paste_permission_prompt_detected"),
        "protected_surface" => Some("protected_surface"),
        "approval_prompt_blocked" => Some("approval_prompt_blocked"),
        "input_injector_unavailable" => Some("input_injector_unavailable"),
        "background_hid_unavailable" => Some("background_hid_unavailable"),
        "partial_touch_injection_refused" => Some("partial_touch_injection_refused"),
        "client_disconnected" => Some("client_disconnected"),
        "secret_handle_required" => Some("secret_handle_required"),
        _ => None,
    };
    if let Some(code) = detail
        .get("code")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return allowlisted(code);
    }
    for key in ["error", "reason"] {
        let Some(text) = detail.get(key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let lower = text.trim().to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("policy denied (")
            && let Some((token, tail)) = rest.split_once(')')
            && (tail.is_empty() || tail.starts_with(':'))
            && let Some(matched) = allowlisted(token)
        {
            return Some(matched);
        }
    }
    None
}

/// Allowlisted canonical refusal subcode extracted from a `driver_not_sent` receipt's
/// `detail.driverDiagnostics` (or `detail.driver_diagnostics`) payload (upstream PR `#60`).
///
/// Inspects `detail` first, falling back to `reason` (including when `detail == "action_refused"`),
/// and returns ONLY static canonical tokens so untrusted strings can never cross the boundary.
pub fn extract_driver_not_sent_code(detail: &serde_json::Value) -> Option<&'static str> {
    let diag = detail
        .get("driverDiagnostics")
        .and_then(serde_json::Value::as_object)
        .or_else(|| {
            detail
                .get("driver_diagnostics")
                .and_then(serde_json::Value::as_object)
        })?;

    let detail_token = diag
        .get("detail")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    if let Some(ref d) = detail_token {
        match d.as_str() {
            "input_injector_busy" => return Some("input_injector_busy"),
            "input_injector_unavailable" => return Some("input_injector_unavailable"),
            "input_gesture_cancelled" => return Some("input_gesture_cancelled"),
            "stale_node" => return Some("stale_node"),
            "target_node_not_found" => return Some("target_node_not_found"),
            "target_not_visible" => return Some("target_not_visible"),
            "occluded_by_higher_window" => return Some("occluded_by_higher_window"),
            "ambiguous_after_ax_reconnect" => return Some("ambiguous_after_ax_reconnect"),
            _ => {}
        }
    }

    if let Some(reason) = diag
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
    {
        match reason.as_str() {
            "previous_gesture_still_in_flight" | "input_injector_busy" => {
                return Some("input_injector_busy");
            }
            "input_injector_unavailable" => return Some("input_injector_unavailable"),
            "gesture_cancelled_before_start" | "input_gesture_cancelled" => {
                return Some("input_gesture_cancelled");
            }
            "target_not_visible" => return Some("target_not_visible"),
            "occluded_by_higher_window" => return Some("occluded_by_higher_window"),
            "target_node_not_found" | "node_key_not_found" => {
                return Some("target_node_not_found");
            }
            "recycled_view_identity_mismatch" | "stale_node" => return Some("stale_node"),
            "ambiguous_after_ax_reconnect" => return Some("ambiguous_after_ax_reconnect"),
            _ => {}
        }
    }

    if detail_token.as_deref() == Some("action_refused") {
        return Some("driver_not_sent");
    }

    None
}

/// Returns `true` when an observation refusal code indicates a transient mid-animation window
/// transition that wait/observe loops may poll past (never bypassing security checks).
pub(crate) fn is_transient_transition_observe_code(code: &str) -> bool {
    matches!(code, "window_offscreen_transition" | "window_not_ready")
}

/// Normalizes a `policy_denied` observation receipt's error code using
/// [`extract_embedded_policy_subcode`] when an allowlisted structured subcode is present.
pub(crate) fn normalize_policy_denied_receipt(receipt: &mut crate::protocol::CommandReceipt) {
    if receipt.verdict == crate::protocol::CommandVerdict::Refused
        && receipt.effect == crate::protocol::ActionEffect::NotSent
        && receipt.error_code.as_deref() == Some("policy_denied")
        && let Some(subcode) = extract_embedded_policy_subcode(&receipt.detail)
    {
        receipt.error_code = Some(subcode.to_owned());
    }
}

/// What a receipt says about the error that stopped a call.
pub(crate) fn error_detail(method: &str, err: &crate::PhoneError) -> serde_json::Value {
    let mut detail = serde_json::json!({ "method": method, "reason": err.to_string() });
    match err {
        crate::PhoneError::Disconnected { cause } => {
            detail[crate::DISCONNECT_DIAGNOSTICS_FIELD] = cause.diagnostics();
        }
        crate::PhoneError::StalePauseEpoch { given_at, current } => {
            detail["code"] = "stale_pause_epoch".into();
            detail["givenPauseEpoch"] = (*given_at).into();
            detail["currentPauseEpoch"] = (*current).into();
        }
        _ => {}
    }
    detail
}

/// The receipt code of a [`crate::PhoneError::PolicyDenied`] with this inner code.
pub(crate) fn policy_denied_code(code: &str) -> &'static str {
    match code {
        "control_lock_denied" => "control_lock_denied",
        "launch_rejected" => "launch_rejected",
        "hard_denied_app" => "hard_denied_app",
        "blocked_bundle" => "blocked_bundle",
        "foreground_app_unknown" => "foreground_app_unknown",
        "foreground_unknown" => "foreground_unknown",
        "app_unresponsive" => "app_unresponsive",
        "foreground_changed" => "foreground_changed",
        "secure_screen_detected" => "secure_screen_detected",
        "secure_screen_active" => "secure_screen_active",
        "secure_element_blocked" => "secure_element_blocked",
        "secure_field_requires_fill_secret" => "secure_field_requires_fill_secret",
        "control_disabled" => "control_disabled",
        "target_covered" => "target_covered",
        "target_disabled" => "target_disabled",
        "incoming_call_active" => "incoming_call_active",
        "screen_not_readable" => "screen_not_readable",
        "operation_id_conflict" => "operation_id_conflict",
        "ambiguous_selector" => "ambiguous_selector",
        "no_focused_field" => "no_focused_field",
        "dex_not_bundled" => "dex_not_bundled",
        "screenshot_consent" => "screenshot_consent",
        "window_not_ready" => "window_not_ready",
        "coord_space_uncalibrated" => "coord_space_uncalibrated",
        "window_offscreen_transition" => "window_offscreen_transition",
        "uiautomation_connect_failed" => "uiautomation_connect_failed",
        "deadline_exceeded" => "deadline_exceeded",
        "blocked_url_scheme" => "blocked_url_scheme",
        "invalid_url" => "invalid_url",
        "url_handler_blocked" => "url_handler_blocked",
        "clipboard_scope_denied" => "clipboard_scope_denied",
        "clipboard_unsupported" => "clipboard_unsupported",
        "screen_context_mismatch" => "screen_context_mismatch",
        "input_injector_unavailable" => "input_injector_unavailable",
        "developer_mode_disabled" => "developer_mode_disabled",
        "developer_mode_required" => "developer_mode_required",
        "ddi_not_mounted" => "ddi_not_mounted",
        "device_locked" => "device_locked",
        "device_lock_state_unknown" => "device_lock_state_unknown",
        "hid_unavailable" => "hid_unavailable",
        "tunnel_unavailable" => "tunnel_unavailable",
        "accessibility_unavailable" => "accessibility_unavailable",
        "screen_capture_unavailable" => "screen_capture_unavailable",
        "operator_only" => "operator_only",
        "ax_timeout" => "ax_timeout",
        "active_call_in_progress" => "active_call_in_progress",
        "protected_surface" => "protected_surface",
        "approval_prompt_blocked" => "approval_prompt_blocked",
        "target_obscured_by_ime" => "target_obscured_by_ime",
        "scroll_not_found" => "scroll_not_found",
        "scroll_max_swipes_reached" => "scroll_max_swipes_reached",
        "scroll_at_edge" => "scroll_at_edge",
        "scroll_keyboard_occludes_surface" => "scroll_keyboard_occludes_surface",
        "driver_not_sent" => "driver_not_sent",
        "input_gesture_cancelled" => "input_gesture_cancelled",
        "target_not_visible" => "target_not_visible",
        "occluded_by_higher_window" => "occluded_by_higher_window",
        "stale_node" => "stale_node",
        "target_node_not_found" => "target_node_not_found",
        "ambiguous_after_ax_reconnect" => "ambiguous_after_ax_reconnect",
        "background_hid_unavailable" => "background_hid_unavailable",
        "partial_touch_injection_refused" => "partial_touch_injection_refused",
        "client_disconnected" => "client_disconnected",
        "secret_handle_required" => "secret_handle_required",
        other => secure_fill_refusal_code(other)
            .or_else(|| sensitive_surface_refusal_code(other))
            .or_else(|| transient_busy_code(other))
            .unwrap_or("policy_denied"),
    }
}

/// Deterministic `error_code -> next_step` recovery playbook shared across host surfaces.
pub fn recovery_next_step(code: &str) -> Option<&'static str> {
    match code {
        "accessibility_busy" => Some(
            "Wait for the other accessibility client to finish, then call phone.observe() again before acting.",
        ),
        "uiautomation_busy" => Some(
            "Wait briefly for the conflicting accessibility client to finish, or call phone.releaseHid() and retry; nothing was sent.",
        ),
        "device_busy" | "driver_busy" | "input_busy" | "input_injector_busy" => Some(
            "The device input queue was busy; nothing was sent. Wait briefly and retry the action.",
        ),
        "input_injector_unavailable" | "hid_unavailable" => Some(
            "The phone input injector is unavailable; nothing was sent. Verify device pairing/control readiness, then retry.",
        ),
        "developer_mode_disabled" | "developer_mode_required" => Some(
            "Enable Developer Mode on the iOS device: Settings -> Privacy & Security -> Developer Mode, restart the device and confirm, then retry phone.observe().",
        ),
        "ddi_not_mounted" => Some(
            "The iPhone's Developer Disk Image is not mounted, so its screen cannot be read. Ask the person to keep the phone unlocked and connected and let Xcode prepare it (Window > Devices and Simulators), then call phone.observe().",
        ),
        "device_locked" | "device_lock_state_unknown" => Some(
            "The phone is locked or its lock state could not be verified; nothing was sent. Ask the person to unlock the device before retrying phone.observe().",
        ),
        "control_lock_denied" => Some(
            "Another owner currently holds control of this device, or it has not been opened yet. Call device.open for this device first, wait for the current holder or call phone.releaseControl() from the owning thread, then retry phone.claimControl().",
        ),
        "operator_only" => Some(
            "This phone is in operator-only mode; nothing was sent. Ask the person to allow agent control for this device before retrying.",
        ),
        "ax_timeout" => Some(
            "The phone accessibility query timed out; nothing was sent. Wait briefly and retry phone.observe().",
        ),
        "tunnel_unavailable" => Some(
            "The USB/CoreDevice tunnel is unavailable; nothing was sent. Reconnect the device or reopen it before retrying phone.observe().",
        ),
        "accessibility_unavailable" => Some(
            "The device accessibility service is unavailable; nothing was sent. Verify accessibility permissions/readiness and retry phone.observe().",
        ),
        "screen_capture_unavailable" => Some(
            "Screen capture is unavailable on this device; nothing was sent. Verify screen capture readiness and retry phone.observe().",
        ),
        "operation_id_conflict" => Some(
            "This operationId was already used with a different command payload; use a fresh operationId for a new action.",
        ),
        "ambiguous_selector" => Some(
            "Multiple elements matched the target. Inspect the returned top @eN candidates or call phone.observe() and target an exact @eN ref.",
        ),
        "no_focused_field" => Some(
            "No text input is focused. Tap one of the suggested @eN input candidates (or call phone.observe()) before typing.",
        ),
        "sensitive_window_visible" => Some(
            "A sensitive app is visible in split-screen or multi-window mode. Ask the person to close it before calling phone.observe().",
        ),
        "recents_sensitive_preview" => Some(
            "App switcher or Recents shows a sensitive app preview. Ask the person to switch to an allowed app before calling phone.observe().",
        ),
        "sensitive_notification_shade" | "secure_overlay_detected" => Some(
            "A sensitive notification shade or secure overlay is active. Ask the person to dismiss it before calling phone.observe().",
        ),
        "surface_metadata_invalid" => Some(
            "GOAT already read the screen again where that was safe. Close any system dialog, wait briefly and call phone.observe(). If it repeats, close and reopen a simulator or emulator with device.close({ shutdown: true }) and device.open; on a physical phone ask the person to look at the screen.",
        ),
        "not_editable" => Some(
            "This element takes no text. Type into a text field from phone.observe(). If a tap turns this element into a field, tap it, call phone.observe(), then type into the new field.",
        ),
        "tainted_session" => Some(
            "Call phone.observe(): an accepted observation clears the taint. phone.releaseHid() lifts stuck touches meanwhile, but keeps the taint. If observing keeps failing, restart a simulator or emulator with device.close({ shutdown: true }) and device.open, or ask the person to unlock or reconnect a physical phone, then call phone.observe().",
        ),
        "coord_space_uncalibrated" => Some(
            "Screenshot coordinate scaling requires a recent screenshot observation. Call phone.observe({ screenshot: true }) first or pass logical coordinates.",
        ),
        "scroll_not_found" => Some(
            "The target did not appear within the scroll limit. Call phone.observe() to verify screen state or reverse scroll direction.",
        ),
        "scroll_max_swipes_reached" => Some(
            "Reached the maximum scroll swipe count without finding the target. Call phone.observe() to inspect the screen or reverse scroll direction.",
        ),
        "scroll_at_edge" => Some(
            "Reached the edge of the scrollable view without finding the target. Call phone.observe() to verify screen state or scroll the opposite way.",
        ),
        "scroll_keyboard_occludes_surface" => Some(
            "The on-screen keyboard covers the scrollable surface; nothing was sent. Dismiss the keyboard, call phone.observe(), and retry scrolling.",
        ),
        "dex_not_bundled" => Some(
            "Repair the phone sidecar installation to restore the missing observation helper, then retry phone.observe().",
        ),
        "screenshot_consent" => Some(
            "Ask the person to approve screen capture on the device before retrying phone.observe().",
        ),
        "window_not_ready"
        | "foreground_app_unknown"
        | "foreground_unknown"
        | "foreground_changed" => {
            Some("Wait for the intended app window to become active, then retry phone.observe().")
        }
        "app_unresponsive" => Some(
            "The foreground app did not answer accessibility queries in time and may be hung; nothing was sent. Report an app hang, or call phone.press('home') to leave it, then phone.observe().",
        ),
        "secure_screen_detected" | "secure_screen_active" => Some(
            "Ask the person to finish the secure step on the device before calling phone.observe().",
        ),
        "secure_element_blocked" => Some(
            "Target or gesture intersects a secure element; nothing was sent. Use phone.fillSecret() for password fields, avoid secure elements in gestures, or ask the person to handle it.",
        ),
        "secure_field_requires_fill_secret" => Some(
            "Call phone.observe() and use phone.fillSecret() with the secure field's ref. Never type a secret with phone.type().",
        ),
        "control_disabled" => Some(
            "The device is in read-only mode; nothing was sent. Ask the person to grant control in Devices, then call phone.claimControl() before mutating.",
        ),
        "blocked_bundle" | "hard_denied_app" => Some(
            "Phone Use cannot interact with this protected app; nothing was sent. Ask the person to handle it and switch to an allowed app before calling phone.observe().",
        ),
        "target_covered" => Some(
            "Another UI element, overlay, sheet, or keyboard covers the target; nothing was sent. Call phone.observe() to inspect what covers it, dismiss the overlay or keyboard, or tap visible coordinates directly.",
        ),
        "target_disabled" => Some(
            "The target element is disabled; nothing was sent. Call phone.observe() to check what prerequisite input or toggle enables this control before retrying.",
        ),
        "screen_not_readable" => Some(
            "The live screen tree could not be fully read to verify secure elements; nothing was sent. Call phone.observe() to verify the screen and retry.",
        ),
        "active_call_in_progress" | "incoming_call_active" => Some(
            "A phone call is active or ringing; nothing was sent. Wait until the call ends, then call phone.observe().",
        ),
        "protected_surface" => Some(
            "Phone Use classified the current screen or preview as a protected surface; nothing was sent. Dismiss the protected preview/sheet or ask the person to handle it, then call phone.observe().",
        ),
        "approval_prompt_blocked" => Some(
            "Phone Use policy blocked tapping this approval control; nothing was sent. Ask the person to review and confirm on the device, or navigate to the permitted screen and call phone.observe().",
        ),
        "target_obscured_by_ime" => Some(
            "The on-screen keyboard covers the target; nothing was sent. Dismiss the keyboard or scroll the target into view, then call phone.observe() and retry.",
        ),
        "paste_permission_prompt_detected" => Some(
            "A system paste-permission prompt appeared; nothing was sent. Ask the person to allow or dismiss the prompt, then call phone.observe().",
        ),
        "driver_not_sent" => Some(
            "The phone driver refused the command before dispatching input; nothing was sent. Call phone.observe() to verify screen state before retrying.",
        ),
        "input_gesture_cancelled" => Some(
            "The gesture was cancelled before starting; nothing was sent. Call phone.observe() to check screen state and retry.",
        ),
        "target_not_visible" => Some(
            "The target element is not currently visible on screen; nothing was sent. Scroll it into view or call phone.observe() before retrying.",
        ),
        "occluded_by_higher_window" => Some(
            "A higher-layer window, sheet, or overlay covers the target; nothing was sent. Call phone.observe(), dismiss the overlay, and retry.",
        ),
        "stale_node" | "target_node_not_found" => Some(
            "The target element is stale or no longer present; nothing was sent. Call phone.observe() to refresh element refs before retrying.",
        ),
        "ambiguous_after_ax_reconnect" => Some(
            "Accessibility reconnected and the target could not be matched unambiguously; nothing was sent. Call phone.observe() for fresh element refs.",
        ),
        "window_offscreen_transition" => Some(
            "The foreground window was mid-transition or offscreen; nothing was sent. Wait briefly and retry phone.observe().",
        ),
        "uiautomation_connect_failed" => Some(
            "Android UiAutomation could not connect; nothing was sent. Verify the emulator or device is unlocked and ADB shell accessibility is available, then retry phone.observe().",
        ),
        "blocked_url_scheme" => Some(
            "This URL scheme is blocked by Phone Use security policy; nothing was sent. Use an https:// or http:// URL, or a link of a GOAT app (goat2://, goat2-dev://).",
        ),
        "invalid_url" => Some(
            "The URL is malformed or contains disallowed characters; nothing was sent. Provide a valid https:// or http:// URL, or a link of a GOAT app such as goat2://pair?pen=...",
        ),
        "url_handler_blocked" => Some(
            "The URL handler resolves to a protected app or could not be verified; nothing was sent. For a GOAT app link, install the GOAT build that registers its scheme, and remove any other app that does. Otherwise ask the person to open it on the phone.",
        ),
        "clipboard_scope_denied" => Some(
            "Phone clipboard access is not granted for this action; nothing was sent. Use phone.type() or request explicit clipboard capability scope.",
        ),
        "clipboard_unsupported" => {
            Some("This phone driver does not support clipboard operations; nothing was sent.")
        }
        "screen_context_mismatch" => Some(
            "The screen context changed during capture (dimensions, rotation, foreground app, or active window); call phone.observe() again.",
        ),
        "background_hid_unavailable" => Some(
            "Headless background HID is unavailable for this iOS Simulator (CoreDevice UniversalHID failed closed without stealing macOS focus); nothing was sent. Verify simulator/Xcode CoreDevice readiness or restart the simulator, then retry phone.observe().",
        ),
        "partial_touch_injection_refused" => Some(
            "A touch gesture failed partway through after initial contact (best-effort ACTION_CANCEL was sent; effect unknown). Call phone.observe() to verify screen state (and phone.releaseHid() if needed) before acting again.",
        ),
        "client_disconnected" => Some(
            "The phone sidecar or device client disconnected before completing the request. Check device.list / screen.discover() and call phone.observe() to verify connection state before retrying.",
        ),
        "secret_handle_required" => Some(
            "A secret handle is required for this secure operation; nothing was sent. Request a credential via goat_handoff_create and pass the secret handle to phone.fillSecret().",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{policy_denied_code, recovery_next_step};

    #[test]
    fn android_observe_refusal_codes_preserve_policy_code_and_recovery_guidance() {
        assert_eq!(
            policy_denied_code("window_offscreen_transition"),
            "window_offscreen_transition"
        );
        assert_eq!(
            policy_denied_code("uiautomation_connect_failed"),
            "uiautomation_connect_failed"
        );

        let transition_step = recovery_next_step("window_offscreen_transition")
            .expect("window_offscreen_transition recovery guidance");
        assert!(transition_step.contains("phone.observe()"));

        let uiauto_step = recovery_next_step("uiautomation_connect_failed")
            .expect("uiautomation_connect_failed recovery guidance");
        assert!(uiauto_step.contains("phone.observe()"));
        assert!(uiauto_step.contains("ADB"));

        assert_eq!(
            policy_denied_code("developer_mode_disabled"),
            "developer_mode_disabled"
        );
        let devmode_step = recovery_next_step("developer_mode_disabled")
            .expect("developer_mode_disabled recovery guidance");
        assert!(devmode_step.contains("Settings"));
        assert!(devmode_step.contains("Developer Mode"));
    }

    #[test]
    fn alpha20_refusal_codes_preserve_policy_code_and_recovery_guidance() {
        for code in [
            "operator_only",
            "ax_timeout",
            "secure_screen_active",
            "active_call_in_progress",
            "target_obscured_by_ime",
            "driver_not_sent",
            "input_gesture_cancelled",
            "target_not_visible",
            "occluded_by_higher_window",
            "stale_node",
            "target_node_not_found",
            "ambiguous_after_ax_reconnect",
            "background_hid_unavailable",
            "partial_touch_injection_refused",
            "client_disconnected",
            "secret_handle_required",
        ] {
            assert_eq!(
                policy_denied_code(code),
                code,
                "policy_denied_code must preserve {code}"
            );
            assert!(
                recovery_next_step(code).is_some(),
                "recovery_next_step must cover {code}"
            );
        }
    }

    #[test]
    fn extract_driver_not_sent_code_allowlist_and_untrusted_rejection() {
        use super::extract_driver_not_sent_code;
        use serde_json::json;

        for (detail, expected) in [
            (
                json!({ "driverDiagnostics": { "detail": "input_injector_busy" } }),
                Some("input_injector_busy"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": " INPUT_INJECTOR_UNAVAILABLE " } }),
                Some("input_injector_unavailable"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "input_gesture_cancelled" } }),
                Some("input_gesture_cancelled"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "stale_node" } }),
                Some("stale_node"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "target_node_not_found" } }),
                Some("target_node_not_found"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "target_not_visible" } }),
                Some("target_not_visible"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "occluded_by_higher_window" } }),
                Some("occluded_by_higher_window"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "ambiguous_after_ax_reconnect" } }),
                Some("ambiguous_after_ax_reconnect"),
            ),
            (
                json!({ "driver_diagnostics": { "detail": "action_refused", "reason": "previous_gesture_still_in_flight" } }),
                Some("input_injector_busy"),
            ),
            (
                json!({ "driver_diagnostics": { "reason": "gesture_cancelled_before_start" } }),
                Some("input_gesture_cancelled"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "target_not_visible" } }),
                Some("target_not_visible"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "occluded_by_higher_window" } }),
                Some("occluded_by_higher_window"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "target_node_not_found" } }),
                Some("target_node_not_found"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "node_key_not_found" } }),
                Some("target_node_not_found"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "recycled_view_identity_mismatch" } }),
                Some("stale_node"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused", "reason": "ambiguous_after_ax_reconnect" } }),
                Some("ambiguous_after_ax_reconnect"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "action_refused" } }),
                Some("driver_not_sent"),
            ),
            (
                json!({ "driverDiagnostics": { "detail": "untrusted_arbitrary_string", "reason": "secret_value_123" } }),
                None,
            ),
            (json!({ "driverDiagnostics": "not_an_object" }), None),
            (json!({}), None),
        ] {
            assert_eq!(
                extract_driver_not_sent_code(&detail),
                expected,
                "unexpected result for {detail}"
            );
        }
    }
}
