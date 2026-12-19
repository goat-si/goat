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

/// Allowlisted observation subcode that `agent-iphone` may embed inside a `policy_denied` receipt's
/// `detail.code` or `"policy denied (<code>): ..."` error prefix.
///
/// Requires an explicit `detail.code` or the exact `"policy denied (<code>)"` prefix so untrusted
/// UI text inside another error message can never spoof a transition refusal code.
pub fn extract_embedded_policy_subcode(detail: &serde_json::Value) -> Option<&'static str> {
    let allowlisted = |raw: &str| match raw.trim().to_ascii_lowercase().as_str() {
        "window_offscreen_transition" => Some("window_offscreen_transition"),
        "window_not_ready" => Some("window_not_ready"),
        "uiautomation_connect_failed" => Some("uiautomation_connect_failed"),
        "uiautomation_busy" => Some("uiautomation_busy"),
        "accessibility_busy" => Some("accessibility_busy"),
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

/// The receipt code of a [`crate::PhoneError::PolicyDenied`] with this inner code.
pub(crate) fn policy_denied_code(code: &str) -> &'static str {
    match code {
        "launch_rejected" => "launch_rejected",
        "hard_denied_app" => "hard_denied_app",
        "blocked_bundle" => "blocked_bundle",
        "foreground_app_unknown" => "foreground_app_unknown",
        "app_unresponsive" => "app_unresponsive",
        "foreground_changed" => "foreground_changed",
        "secure_screen_detected" => "secure_screen_detected",
        "secure_element_blocked" => "secure_element_blocked",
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
        "device_locked" => "device_locked",
        "hid_unavailable" => "hid_unavailable",
        "tunnel_unavailable" => "tunnel_unavailable",
        "accessibility_unavailable" => "accessibility_unavailable",
        "screen_capture_unavailable" => "screen_capture_unavailable",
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
        "device_locked" => Some(
            "The phone is locked; nothing was sent. Ask the person to unlock the device before retrying phone.observe().",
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
            "Surface metadata was missing attestation or malformed; nothing was sent. Call phone.observe() to re-verify the screen state.",
        ),
        "coord_space_uncalibrated" => Some(
            "Screenshot coordinate scaling requires a recent screenshot observation. Call phone.observe({ screenshot: true }) first or pass logical coordinates.",
        ),
        "scroll_not_found" => Some(
            "The target did not appear within the scroll limit. Call phone.observe() to verify screen state or reverse scroll direction.",
        ),
        "dex_not_bundled" => Some(
            "Repair the phone sidecar installation to restore the missing observation helper, then retry phone.observe().",
        ),
        "screenshot_consent" => Some(
            "Ask the person to approve screen capture on the device before retrying phone.observe().",
        ),
        "window_not_ready" | "foreground_app_unknown" | "foreground_changed" => {
            Some("Wait for the intended app window to become active, then retry phone.observe().")
        }
        "app_unresponsive" => Some(
            "The foreground app did not answer accessibility queries in time and may be hung; nothing was sent. Report an app hang, or call phone.press('home') to leave it, then phone.observe().",
        ),
        "secure_screen_detected" | "secure_element_blocked" => Some(
            "Ask the person to finish the secure step on the device before calling phone.observe().",
        ),
        "window_offscreen_transition" => Some(
            "The foreground window was mid-transition or offscreen; nothing was sent. Wait briefly and retry phone.observe().",
        ),
        "uiautomation_connect_failed" => Some(
            "Android UiAutomation could not connect; nothing was sent. Verify the emulator or device is unlocked and ADB shell accessibility is available, then retry phone.observe().",
        ),
        "blocked_url_scheme" => Some(
            "This URL scheme is blocked by Phone Use security policy; nothing was sent. Use an allowed https:// or http:// URL.",
        ),
        "invalid_url" => Some(
            "The URL is malformed or contains disallowed characters; nothing was sent. Provide a valid https:// or http:// URL.",
        ),
        "url_handler_blocked" => Some(
            "The URL handler resolves to a protected app or could not be verified; nothing was sent. Ask the person to open it on the phone.",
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
}
