//! Helpers of the phone engine: argument parsing, refusal and adapter error mapping, the host
//! secret ref provider and device discovery matching.
use super::*;

pub(super) fn invalid_arg(message: &'static str) -> PhoneError {
    PhoneError::new("invalid_argument", message, Effect::NotSent)
        .with_next_step("Correct the indicated argument before calling the phone method again.")
}

/// This engine drives only this host's phones; `screen.phone({ host })` goes through the host's
/// [super::super::RoutingPhoneEngine].
pub(super) fn remote_binding_refused() -> PhoneError {
    PhoneError::not_sent(
        "remote_phone_unavailable",
        "This host cannot reach phones on other machines here; nothing was sent.",
    )
}

/// A curtain the device itself reported (not the host gate, see `phone_engine_curtain.rs`).
const PRIVACY_CURTAIN_NEXT_STEP: &str = "Call phone.observe() until privacyCurtainActive is false, then retry. If a person is using the phone or a secure step is on screen, wait for them to finish.";

pub(super) fn current_unix_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn parse_secret_handle_arg(args: &Value) -> Result<String, PhoneError> {
    let mut found: Option<String> = None;
    for key in ["handle", "secretRef", "secret_ref"] {
        let Some(candidate) = args.get(key) else {
            continue;
        };
        if candidate.is_null() {
            continue;
        }
        let s = candidate
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_arg("Secret handle must be a nonempty string."))?;
        if let Some(prev) = &found
            && prev != s
        {
            return Err(invalid_arg(
                "Pass either handle or secretRef, not conflicting values.",
            ));
        }
        found = Some(s.to_owned());
    }
    let handle =
        found.ok_or_else(|| invalid_arg("Required string argument is missing or empty."))?;
    let looks_like_element_ref = handle
        .strip_prefix("@e")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if looks_like_element_ref {
        return Err(invalid_arg(
            "phone.fillSecret requires a secret handle or secretRef, not an @eN element ref.",
        ));
    }
    Ok(handle)
}

pub(super) fn parse_phone_ref_and_snapshot(
    args: &Value,
) -> Result<(String, Option<SnapshotId>), PhoneError> {
    let nested = args.get("elementRef").or_else(|| args.get("element_ref"));
    let mut found: Option<String> = None;
    for candidate in [
        args.get("ref"),
        args.get("refId"),
        args.get("ref_id"),
        nested.and_then(|n| n.get("ref")),
        nested.and_then(|n| n.get("refId")),
        nested.and_then(|n| n.get("ref_id")),
    ]
    .into_iter()
    .flatten()
    {
        if candidate.is_null() {
            continue;
        }
        let s = candidate
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_arg("Phone element ref/refId must be a nonempty string."))?;
        if let Some(prev) = &found
            && prev != s
        {
            return Err(invalid_arg(
                "Pass either ref or refId, not conflicting values.",
            ));
        }
        found = Some(s.to_owned());
    }
    let ref_id =
        found.ok_or_else(|| invalid_arg("Required string argument is missing or empty."))?;
    let valid_ref = ref_id
        .strip_prefix("@e")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if !valid_ref {
        return Err(invalid_arg(
            "Phone element target ref/refId must match @e<digits>.",
        ));
    }
    let snapshot_id = match parse_optional_snapshot_id(args)? {
        Some(snap) => Some(snap),
        None => match nested {
            Some(n) => parse_optional_snapshot_id(n)?,
            None => None,
        },
    };
    Ok((ref_id, snapshot_id))
}

pub(super) fn parse_nonempty_str(
    args: &Value,
    primary: &str,
    fallback: &str,
) -> Result<String, PhoneError> {
    args.get(primary)
        .or_else(|| args.get(fallback))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid_arg("Required string argument is missing or empty."))
}

pub(super) fn parse_optional_snapshot_id(args: &Value) -> Result<Option<SnapshotId>, PhoneError> {
    match args.get("snapshotId").or_else(|| args.get("snapshot_id")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => SnapshotId::new(s.clone())
            .map(Some)
            .map_err(|_| invalid_arg("snapshotId must not be empty.")),
        Some(_) => Err(invalid_arg("snapshotId must be a string.")),
    }
}

pub(super) fn parse_optional_phone_ref_id(
    args: &Value,
    keys: &[&str],
) -> Result<Option<String>, PhoneError> {
    for key in keys {
        let Some(candidate) = args.get(*key) else {
            continue;
        };
        if candidate.is_null() {
            continue;
        }
        let raw = if let Some(s) = candidate.as_str() {
            s
        } else if let Some(obj) = candidate.as_object() {
            obj.get("ref")
                .or_else(|| obj.get("refId"))
                .or_else(|| obj.get("ref_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| invalid_arg("Phone target object must contain ref/refId."))?
        } else {
            return Err(invalid_arg(
                "Phone target refId must be a string or target object.",
            ));
        };
        let trimmed = raw.trim();
        let valid = trimmed
            .strip_prefix("@e")
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        if !valid {
            return Err(invalid_arg(
                "Phone element target ref/refId must match @e<digits>.",
            ));
        }
        return Ok(Some(trimmed.to_owned()));
    }
    Ok(None)
}

pub(super) fn unknown_phone_error(raw: &str) -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(
        "unknown_outcome",
        "Phone action outcome is unverifiable; physical input may have committed.",
        Effect::Unknown,
    )
    .with_next_step(UNCERTAIN_INPUT_STEP)
    .with_raw_code(token.clone())
    .with_detail(token)
}

const UNCERTAIN_INPUT_STEP: &str =
    "Do not repeat the input. Call phone.observe() in a new cell and verify what changed.";

// Registered drivers wrap guard denials in policy_denied with a nested code.
// Only known policy codes can select guidance. Never relay the free-form reason.
fn policy_code(code: &str) -> &str {
    match code {
        "hard_denied_app"
        | "blocked_bundle"
        | "secure_screen_detected"
        | "secure_element_blocked"
        | "secure_field_requires_fill_secret"
        | "control_disabled"
        | "foreground_app_unknown"
        | "app_unresponsive"
        | "stale_observation"
        | "foreground_changed"
        | "sensitive_window_visible"
        | "recents_sensitive_preview"
        | "sensitive_notification_shade"
        | "secure_overlay_detected"
        | "operation_id_conflict"
        | "ambiguous_selector"
        | "no_focused_field"
        | "uiautomation_busy"
        | "accessibility_busy"
        | "device_busy"
        | "driver_busy"
        | "input_busy"
        | "window_offscreen_transition"
        | "uiautomation_connect_failed"
        | "deadline_exceeded"
        | "developer_mode_disabled" => code,
        _ => "policy_denied",
    }
}

/// Maps an unclassified or transport-failed receipt onto a strictly static allowlisted diagnostic
/// token. Free-form untrusted strings from `receipt.detail` are inspected only for classification
/// and are never echoed into host logs.
pub(super) fn classify_diagnostic_cause(receipt: &CommandReceipt) -> &'static str {
    let mut text = String::new();
    for field in [
        receipt.error_code.as_deref(),
        receipt.detail.get("error").and_then(Value::as_str),
        receipt.detail.get("reason").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&field.to_ascii_lowercase());
    }

    if goat2_phone::is_developer_mode_disabled_text(&text) {
        "developer_mode_disabled"
    } else if text.contains("dex_not_bundled")
        || (text.contains("dex")
            && (text.contains("not bundled")
                || text.contains("missing")
                || text.contains("not found")))
    {
        "dex_not_bundled"
    } else if text.contains("uiautomation_connect_failed")
        || (text.contains("uiautomation") && text.contains("connect"))
    {
        "uiautomation_connect_failed"
    } else if text.contains("window_offscreen_transition")
        || (text.contains("offscreen") && text.contains("transition"))
    {
        "window_offscreen_transition"
    } else if text.contains("timed out") || text.contains("timeout") || text.contains("deadline") {
        "timeout"
    } else if text.contains("connection refused") || text.contains("econnrefused") {
        "connection_refused"
    } else if text.contains("broken pipe") || text.contains("epipe") {
        "broken_pipe"
    } else if text.contains("closed connection")
        || text.contains("unexpected eof")
        || text.contains("eof")
    {
        "eof"
    } else if text.contains("line limit") || text.contains("8 mib") {
        "line_limit_exceeded"
    } else if text.contains("malformed uds json")
        || text.contains("malformed")
        || text.contains("invalid observe receipt")
        || text.contains("invalid act receipt")
        || text.contains("invalid batch receipt")
        || text.contains("json")
    {
        "malformed_json"
    } else if text.contains("adb")
        || text.contains("device offline")
        || text.contains("device unauthorized")
    {
        "adb_fail"
    } else {
        "unknown_transport"
    }
}

fn log_unclassified_receipt(raw_code: &str, receipt: &CommandReceipt) {
    let static_raw_code: &'static str = match raw_code {
        "transport_error" => "transport_error",
        "unknown_outcome" => "unknown_outcome",
        "phone_refused" => "phone_refused",
        "policy_denied" => "policy_denied",
        "window_offscreen_transition" => "window_offscreen_transition",
        "uiautomation_connect_failed" => "uiautomation_connect_failed",
        "developer_mode_disabled" => "developer_mode_disabled",
        _ => "unrecognized_code",
    };
    let verdict: &'static str = match receipt.verdict {
        CommandVerdict::Confirmed => "confirmed",
        CommandVerdict::Refused => "refused",
        CommandVerdict::Unverifiable => "unverifiable",
    };
    let effect: &'static str = match receipt.effect {
        ActionEffect::Done => "done",
        ActionEffect::NotSent => "not_sent",
        ActionEffect::Unknown => "unknown",
    };
    let cause: &'static str = classify_diagnostic_cause(receipt);
    tracing::warn!(
        target: "goat2_host_screen::screen::phone_port::engine",
        raw_code = static_raw_code,
        verdict = verdict,
        effect = effect,
        cause = cause,
        "phone receipt mapped to transport/unknown refusal"
    );
}

pub(super) fn map_receipt(
    receipt: CommandReceipt,
    is_effecting: bool,
) -> Result<PhoneReply, PhoneError> {
    match (receipt.verdict, receipt.effect) {
        (CommandVerdict::Confirmed, ActionEffect::Done) => Ok(PhoneReply {
            value: receipt.detail,
            effect: if is_effecting {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: None,
        }),
        (CommandVerdict::Unverifiable, _) | (_, ActionEffect::Unknown) => {
            let raw = receipt.error_code.as_deref().unwrap_or("unknown_outcome");
            if raw == "transport_error" {
                log_unclassified_receipt(raw, &receipt);
            }
            Err(unknown_phone_error(raw))
        }
        (CommandVerdict::Refused, ActionEffect::NotSent)
        | (CommandVerdict::Confirmed, ActionEffect::NotSent) => {
            let mut raw = match receipt.error_code.as_deref() {
                Some("policy_denied") => policy_code(
                    receipt
                        .detail
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ),
                Some(code) => code,
                None => "phone_refused",
            };
            if goat2_phone::is_developer_mode_disabled_code(raw)
                || (matches!(
                    raw,
                    "transport_error" | "mount_failed" | "command_failed" | "phone_refused"
                ) && classify_diagnostic_cause(&receipt) == "developer_mode_disabled")
            {
                raw = goat2_phone::DEVELOPER_MODE_DISABLED_CODE;
            }
            if raw == "transport_error" || static_refusal_info(raw).0 == "phone_refused" {
                log_unclassified_receipt(raw, &receipt);
            }
            Err(refusal(raw))
        }
        (CommandVerdict::Refused, ActionEffect::Done) => {
            Err(unknown_phone_error("refused_after_done"))
        }
    }
}

pub(super) fn static_refusal_info(raw_code: &str) -> (&'static str, &'static str, &'static str) {
    match raw_code {
        "credential_unavailable" | "secret_not_found" | "secret_unavailable" => (
            "credential_unavailable",
            "The secret ref is unknown, expired, already used, from another project, or its store is unavailable; nothing was sent.",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        "secret_scope_mismatch" => (
            "secret_scope_mismatch",
            "This secret ref is bound to a website sign-in, login or card and cannot be typed on a phone; nothing was sent.",
            "Ask the person for a credential meant for this app with goat_handoff_create.",
        ),
        "device_locked" => (
            "device_locked",
            "The phone is locked or its lock state is unknown; host secrets are typed only on an unlocked phone. Nothing was sent.",
            "Ask the person to unlock the phone, then call phone.observe() and retry.",
        ),
        "secret_destination_refused" => (
            "secret_destination_refused",
            "The foreground app is a web browser or unknown; host secrets are typed only into a known app. Nothing was sent.",
            "Use tab.fillSecret for websites, or ask the person to enter it on the phone.",
        ),
        "secret_fill_unsupported" => (
            "secret_fill_unsupported",
            "This phone's driver cannot take a host secret yet; nothing was sent.",
            "Ask the person to enter the credential on the phone with goat_handoff_create.",
        ),
        "privacy_curtain_active" => (
            "privacy_curtain_active",
            "The phone reported its privacy curtain (a person using it, or a protected step on screen); phone action was refused before sending.",
            PRIVACY_CURTAIN_NEXT_STEP,
        ),
        "stale_observation" => (
            "stale_observation",
            "The screen changed since the last observation, so the phone refused the input; nothing was sent.",
            "Call phone.observe() and act on the fresh snapshot right away, in the same cell. On a screen that keeps updating, target an element that stays put (tab bar, header) by its fresh ref.",
        ),
        "stale_control_epoch" => (
            "stale_control_epoch",
            "Phone control epoch is stale; another controller or pause preempted this lease.",
            "Re-claim phone control before acting again.",
        ),
        "control_locked" | "missing_control_epoch" => (
            "control_locked",
            "Phone is read-only; claim control before mutating.",
            "Call phone.claimControl() before mutating.",
        ),
        "control_paused" | "device_paused" => (
            "control_paused",
            "Phone is paused after human takeover or emergency stop.",
            "Resume the device and re-claim control.",
        ),
        "emergency_stopped" => (
            "emergency_stopped",
            "Phone emergency stop is active.",
            "Resume from emergency stop and re-claim control.",
        ),
        "tainted_session" => (
            "tainted_session",
            "Phone session is tainted after an unverifiable action.",
            "Observe the phone and clear taint before acting.",
        ),
        "stale_snapshot" | "no_active_snapshot" | "element_not_found" | "stale_reference" => (
            "stale_reference",
            "Phone element or snapshot reference is stale.",
            "Call phone.observe() to refresh element references.",
        ),
        "wait_auth_pending" => (
            "wait_auth_pending",
            "Human authentication handoff is pending on this phone.",
            "Complete human authentication before acting.",
        ),
        "wait_auth_timeout" => (
            "wait_auth_timeout",
            "The person did not finish unlocking or authenticating on the phone in time. GOAT sent no input and has closed the handoff.",
            "Ask the person to unlock the phone, then call phone.waitAuth() again or phone.observe().",
        ),
        "wait_auth_unverified" => (
            "wait_auth_unverified",
            "The phone never showed a lock screen or secure prompt, so GOAT could not watch a person authenticate. GOAT sent no input and has closed the handoff.",
            "Call phone.observe(); use phone.waitAuth() only while the phone is locked or shows a passcode or password prompt.",
        ),
        "wait_auth_expired"
        | "wait_auth_not_pending"
        | "wait_auth_invalid_token"
        | "wait_auth_token_reused"
        | "wait_auth_intent_mismatch" => (
            "wait_auth_expired",
            "The authentication handoff ended before GOAT could resume it. GOAT sent no input.",
            "Call phone.observe() to check the phone, then call phone.waitAuth() again if it is still locked.",
        ),
        "incoming_call_active" => (
            "incoming_call_active",
            "Incoming call overlay detected; phone action refused.",
            "Wait until the incoming call ends.",
        ),
        "no_secure_target_detected" => (
            "no_secure_target_detected",
            "No secure field or keypad detected for secret fill; nothing was sent.",
            "Call phone.observe() on the screen with the secure field or keypad, then phone.fillSecret(handle, mode, obs.ref(n)).",
        ),
        "secure_target_required" => (
            "secure_target_required",
            "A text secret fill on an unlocked screen needs the secure field as its target; nothing was sent.",
            "Call phone.observe(), then phone.fillSecret(handle, 'text', obs.ref(n)) with the password field's ref.",
        ),
        "target_not_secure_field" => (
            "target_not_secure_field",
            "The target of this secret fill is not a secure (password) field; nothing was sent.",
            "Call phone.observe() and pass the secure field's ref: phone.fillSecret(handle, mode, obs.ref(n)).",
        ),
        "keypad_target_required" => (
            "keypad_target_required",
            "A keypad secret fill needs the passcode keypad on screen as its target; nothing was sent.",
            "Call phone.observe() on the keypad screen, then phone.fillSecret(handle, 'keypad', obs.ref(n)) or use 'text' with the secure field.",
        ),
        "phone_unavailable" => (
            "phone_unavailable",
            "Phone automation sidecar is not provisioned or unavailable on this host.",
            "Install or bundle the agent-iphone sidecar (or enable GOAT2_PHONE_AUTO_INSTALL=1) and retry screen.phone().",
        ),
        "adb_unavailable" => (
            "phone_unavailable",
            "The Android ADB server could not be reached by the phone automation sidecar; nothing was sent.",
            "Start the ADB server (`adb start-server`), verify `adb devices` and `ANDROID_ADB_SERVER_PORT`, then retry screen.phone().",
        ),
        "sidecar_abi_unsupported" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) cannot start on this host: this OS's system libraries are older than the sidecar build requires (detail names the missing version). Nothing was sent to the phone.",
            "Retrying will fail the same way. Update GOAT to a build whose agent-iphone sidecar supports this OS, or use a phone attached to another machine with screen.phone({ host }).",
        ),
        "sidecar_launch_failed" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) failed to start on this host (detail names the failure). Nothing was sent to the phone.",
            "Reinstall or update GOAT so the agent-iphone sidecar is replaced, then retry screen.phone().",
        ),
        "sidecar_provision_failed" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) could not be downloaded, verified or installed on this host (detail names the step). Nothing was sent to the phone.",
            "Check network access to github.com and free disk space, then retry screen.phone().",
        ),
        "device_not_found" => (
            "device_not_found",
            "Phone device was not found.",
            "Verify the device is connected and re-bind.",
        ),
        "invalid_argument" => (
            "invalid_argument",
            "Invalid phone command argument.",
            "Check argument types and ranges.",
        ),
        "launch_rejected" => (
            "launch_rejected",
            "The requested application could not be launched on this phone; nothing was sent.",
            "Verify the app bundle or package identifier is installed and launchable, then retry.",
        ),
        "hard_denied_app" | "blocked_bundle" => (
            "hard_denied_app",
            "Phone Use cannot open, observe or control this sensitive app.",
            "Stop and let the person handle this app. Resume with phone.observe() only after they switch to an allowed app.",
        ),
        "secure_screen_detected" | "secure_element_blocked" => (
            "secure_screen_detected",
            "Phone Use cannot interact with this protected screen or element.",
            "Ask the person to complete the protected step on the phone, then call phone.observe() on the next screen.",
        ),
        "secure_field_requires_fill_secret" => (
            "secure_field_requires_fill_secret",
            "A secure field requires a secret handle.",
            "Call phone.observe() and use phone.fillSecret with the secure field's ref. Never type the secret as text.",
        ),
        "foreground_app_unknown" => (
            "foreground_app_unknown",
            "The foreground app could not be identified.",
            "Ask the person to bring an allowed app to the foreground, then call phone.observe() to verify it.",
        ),
        "app_unresponsive" => (
            "app_unresponsive",
            "The foreground app is too slow to answer accessibility queries, so it could not be identified; nothing was sent.",
            goat2_phone::recovery_next_step("app_unresponsive").unwrap_or(
                "The app may be hung. Report an app hang, or call phone.press('home') to leave it, then phone.observe().",
            ),
        ),
        "foreground_changed" => (
            "foreground_changed",
            "The foreground app changed since the last observation.",
            "Call phone.observe() and verify the intended app before selecting a new target.",
        ),
        "control_disabled" => (
            "control_disabled",
            "The device is read-only.",
            "Ask the person to grant control in Devices, then call phone.claimControl() before sending input.",
        ),
        "policy_denied" => (
            "policy_denied",
            "Phone action denied by policy guard.",
            "Stop and ask the person to handle the blocked step on the phone. Resume only on an allowed screen.",
        ),
        "wait_timeout" => (
            "wait_timeout",
            "The phone wait ran out of time; a wait sends no input, so nothing was sent.",
            "Call phone.observe() to see the screen, then wait again or act.",
        ),
        "wait_inconclusive" => (
            "wait_inconclusive",
            "The phone screen could not be read completely (locked, secure, curtained or unreadable), so it cannot show the text is gone; nothing was sent.",
            "Call phone.observe() and check the lock and privacy state before waiting again.",
        ),
        "wait_unverified" => (
            "wait_unverified",
            "The phone wait could not confirm its result; a wait sends no input, so nothing was sent.",
            "Call phone.observe() and wait again.",
        ),
        "deadline_exceeded" => (
            "deadline_exceeded",
            "Too little time is left in this cell to wait on the phone or see an input's outcome; nothing was sent.",
            "Continue in a new cell, which starts with a fresh time budget; on a physical phone give it more with limits.cellWallMs.",
        ),
        "uiautomation_busy" | "accessibility_busy" => (
            "uiautomation_busy",
            "Phone accessibility service is momentarily busy; nothing was sent.",
            goat2_phone::recovery_next_step("uiautomation_busy")
                .unwrap_or("Wait briefly and retry; nothing was sent."),
        ),
        "device_busy" | "driver_busy" | "input_busy" => (
            "device_busy",
            "Phone input queue is momentarily busy; nothing was sent.",
            goat2_phone::recovery_next_step("device_busy")
                .unwrap_or("Wait briefly and retry; nothing was sent."),
        ),
        "operation_id_conflict" => (
            "operation_id_conflict",
            "This operationId was already used with a different command payload; nothing was sent.",
            goat2_phone::recovery_next_step("operation_id_conflict")
                .unwrap_or("Use a fresh operationId for a new command."),
        ),
        "ambiguous_selector" => (
            "ambiguous_selector",
            "Multiple elements matched the selector; nothing was sent.",
            goat2_phone::recovery_next_step("ambiguous_selector")
                .unwrap_or("Inspect the returned candidates or call phone.observe()."),
        ),
        "no_focused_field" => (
            "no_focused_field",
            "No text field is currently focused on the phone; nothing was sent.",
            goat2_phone::recovery_next_step("no_focused_field")
                .unwrap_or("Tap a text input candidate before typing."),
        ),
        "sensitive_window_visible" => (
            "sensitive_window_visible",
            "A sensitive app is visible in multi-window or split-screen mode; nothing was sent.",
            goat2_phone::recovery_next_step("sensitive_window_visible")
                .unwrap_or("Ask the person to close the sensitive window."),
        ),
        "recents_sensitive_preview" => (
            "recents_sensitive_preview",
            "Recents or app switcher shows a sensitive app preview; nothing was sent.",
            goat2_phone::recovery_next_step("recents_sensitive_preview")
                .unwrap_or("Ask the person to switch to an allowed app."),
        ),
        "sensitive_notification_shade" | "secure_overlay_detected" => (
            if raw_code == "secure_overlay_detected" {
                "secure_overlay_detected"
            } else {
                "sensitive_notification_shade"
            },
            "A sensitive notification shade or secure overlay is active; nothing was sent.",
            goat2_phone::recovery_next_step(raw_code)
                .unwrap_or("Ask the person to dismiss the overlay."),
        ),
        "surface_metadata_invalid" => (
            "surface_metadata_invalid",
            "Phone surface metadata was explicitly unattested or malformed; nothing was sent.",
            goat2_phone::recovery_next_step("surface_metadata_invalid")
                .unwrap_or("Call phone.observe() to re-verify the screen state."),
        ),
        "coord_space_uncalibrated" => (
            "coord_space_uncalibrated",
            "Screenshot coordinate space is not calibrated yet; nothing was sent.",
            goat2_phone::recovery_next_step("coord_space_uncalibrated").unwrap_or(
                "Call phone.observe({ screenshot: true }) before using coordSpace='screenshot'.",
            ),
        ),
        "scroll_not_found" => (
            "scroll_not_found",
            "The requested target did not become visible within the scroll limit.",
            goat2_phone::recovery_next_step("scroll_not_found")
                .unwrap_or("Call phone.observe() to inspect the current screen."),
        ),
        "window_offscreen_transition" => (
            "window_offscreen_transition",
            "The foreground window is mid-transition or offscreen; nothing was sent.",
            goat2_phone::recovery_next_step("window_offscreen_transition").unwrap_or(
                "Wait briefly for the window transition to settle, then retry phone.observe().",
            ),
        ),
        "uiautomation_connect_failed" => (
            "uiautomation_connect_failed",
            "Android UiAutomation could not connect on this device; nothing was sent.",
            goat2_phone::recovery_next_step("uiautomation_connect_failed").unwrap_or(
                "Verify the Android emulator or device is unlocked and ADB shell accessibility is available, then retry phone.observe().",
            ),
        ),
        "developer_mode_disabled" => (
            "developer_mode_disabled",
            "Developer Mode is off on this iOS device; nothing was sent.",
            goat2_phone::recovery_next_step("developer_mode_disabled")
                .unwrap_or(goat2_phone::DEVELOPER_MODE_REMEDIATION),
        ),
        _ => (
            "phone_refused",
            "Phone command was refused before sending.",
            "Call phone.observe() to check the current app and target. If the cause is unclear, ask the person to take over.",
        ),
    }
}

pub(super) fn map_lock_denied(denied: ControlLockDenied) -> PhoneError {
    let raw = denied.error_code();
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

pub(super) fn refusal(raw: &str) -> PhoneError {
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

/// One call's view of a host secret ref the vault reserved for this fill: resolves only that ref,
/// at most once, and keeps its error texts fixed. The vault already refused website-bound, login
/// and card refs and settles the ref from the call's receipt.
pub(super) struct HostSecretRefProvider {
    pub(super) secret_ref: crate::secrets::SecretRef,
    pub(super) value: std::sync::Mutex<Option<goat2_phone::SecretValue>>,
}

/// What a device fill accepts: 1..=8192 characters with no control characters.
pub(super) fn typeable_secret(raw: &str) -> Result<goat2_phone::SecretValue, ()> {
    let ok = !raw.is_empty() && raw.chars().count() <= 8192 && !raw.chars().any(char::is_control);
    ok.then(|| goat2_phone::SecretValue::new(raw.to_owned()))
        .ok_or(())
}

#[async_trait]
impl goat2_phone::SecretProvider for HostSecretRefProvider {
    fn provider_id(&self) -> &'static str {
        "host_secret_requests"
    }

    fn requires_unlocked_device(&self) -> bool {
        true
    }

    async fn list_aliases(&self) -> Result<Vec<goat2_phone::SecretAliasMeta>, AdapterError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        _scope: &goat2_phone::SecretAccessScope,
    ) -> Result<goat2_phone::SecretValue, AdapterError> {
        if handle.as_str() != self.secret_ref.as_str() {
            return Err(AdapterError::SecretNotFound(
                "credential unavailable".to_owned(),
            ));
        }
        self.value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| AdapterError::SecretNotFound("credential unavailable".to_owned()))
    }
}

pub(super) fn is_paused_denial_code(code: &str) -> bool {
    matches!(
        code,
        "device_paused" | "control_paused" | "computer_use_emergency_stopped"
    )
}

pub(super) fn reconcile_describe_summary(
    summary: &mut Value,
    device_id: &str,
    decision: &PhoneAccessDecision,
    engine_emergency_stopped: bool,
    device_stopped: bool,
) {
    let denied_code = match decision {
        PhoneAccessDecision::Allowed => None,
        PhoneAccessDecision::Denied { code, .. } => Some(*code),
    };
    let force_estop =
        engine_emergency_stopped || denied_code == Some("computer_use_emergency_stopped");
    let force_paused = device_stopped || denied_code.is_some_and(is_paused_denial_code);
    let clamp_control = denied_code.is_some() || force_paused;

    if force_estop && let Some(obj) = summary.as_object_mut() {
        obj.insert("emergencyStopped".into(), json!(true));
    }
    if !clamp_control {
        return;
    }
    let clamp_entry = |entry: &mut Value| {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("allowControl".into(), json!(false));
            obj.insert("owner".into(), Value::Null);
            if force_paused {
                obj.insert("paused".into(), json!(true));
            }
        }
    };
    if let Some(locks) = summary.get_mut("locks") {
        match locks {
            Value::Array(items) => {
                for item in items.iter_mut() {
                    let matches_device = item
                        .get("deviceId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id.eq_ignore_ascii_case(device_id));
                    if matches_device {
                        clamp_entry(item);
                    }
                }
            }
            Value::Object(map) => {
                for (key, entry) in map.iter_mut() {
                    if key.eq_ignore_ascii_case(device_id) {
                        clamp_entry(entry);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(lock) = summary.get_mut("lock") {
        clamp_entry(lock);
    }
}

fn strip_android_transport_prefix(requested: &str) -> Option<&str> {
    let trimmed = requested.trim();
    for prefix in ["android:", "adb:"] {
        if let Some(head) = trimmed.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            let rest = trimmed[prefix.len()..].trim();
            if !rest.is_empty() {
                return Some(rest);
            }
        }
    }
    None
}

fn match_device_in<'a>(
    devices: &'a [DeviceDescriptor],
    requested: &str,
    android_only: bool,
) -> Option<&'a DeviceDescriptor> {
    let eligible = |d: &&DeviceDescriptor| {
        !android_only
            || matches!(
                d.platform,
                goat2_phone::Platform::AndroidEmulator | goat2_phone::Platform::PhysicalAndroid
            )
    };
    devices
        .iter()
        .filter(eligible)
        .find(|d| d.device_id == requested)
        .or_else(|| {
            devices
                .iter()
                .filter(eligible)
                .find(|d| d.device_id.eq_ignore_ascii_case(requested))
        })
        .or_else(|| {
            let mut matches = devices.iter().filter(|d| {
                d.platform == goat2_phone::Platform::AndroidEmulator
                    && d.name.eq_ignore_ascii_case(requested)
            });
            let first = matches.next()?;
            if matches.next().is_some() {
                None
            } else {
                Some(first)
            }
        })
}

pub(super) fn find_device_match<'a>(
    devices: &'a [DeviceDescriptor],
    requested: &str,
) -> Option<&'a DeviceDescriptor> {
    let trimmed = requested.trim();
    match_device_in(devices, trimmed, false).or_else(|| {
        strip_android_transport_prefix(trimmed)
            .and_then(|stripped| match_device_in(devices, stripped, true))
    })
}

const DISCOVERY_ERR_SCAN_BYTES: usize = 4096;

pub(super) fn map_discovery_error(err: &str) -> PhoneError {
    if let Some(failure) = goat2_phone::SidecarFailure::parse(err) {
        return sidecar_failure_refusal(&failure);
    }
    let mut end = err.len().min(DISCOVERY_ERR_SCAN_BYTES);
    while end > 0 && !err.is_char_boundary(end) {
        end -= 1;
    }
    let lower = err[..end].to_ascii_lowercase();
    if lower.contains("adb")
        && (lower.contains("connection refused")
            || lower.contains("econnrefused")
            || lower.contains("list_devices")
            || lower.contains("5037")
            || lower.contains("smart-socket")
            || lower.contains("adb server"))
    {
        return refusal("adb_unavailable");
    }
    let (code, message, next_step) = static_refusal_info("phone_unavailable");
    let token = SafeRefusalCode::parse_or_unknown("phone_unavailable");
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

/// A sidecar that could not be provisioned or started (#5820): nothing reached the phone, so
/// the refusal is `NotSent`; the raw code names the failure class and the detail its reason
/// (for example `sidecar_abi_unsupported` / `glibc_2_39_required`).
pub(super) fn sidecar_failure_refusal(failure: &goat2_phone::SidecarFailure) -> PhoneError {
    let raw = failure.kind.code();
    let (code, message, next_step) = static_refusal_info(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(SafeRefusalCode::parse_or_unknown(raw))
        .with_detail(SafeRefusalCode::parse_or_unknown(failure.detail()))
}

/// Maps a pre-dispatch `handle_bind` adapter failure (#5820). Unlike post-bind input calls
/// (`map_adapter_error`), a transport failure during bind/discovery cannot have committed a
/// device action, so it reports `Effect::NotSent` with `phone_unavailable` instead of
/// `unknown_outcome` (`possibleCommit: true`). A sidecar provisioning or launch failure keeps
/// its specific reason.
pub(super) fn map_bind_adapter_error(err: &AdapterError) -> PhoneError {
    match err {
        AdapterError::Transport(detail) => map_discovery_error(detail),
        other => map_adapter_error(other, Effect::NotSent),
    }
}

pub(super) fn map_adapter_error(err: &AdapterError, default_effect: Effect) -> PhoneError {
    let raw = match err {
        AdapterError::StaleControlEpoch { .. } => "stale_control_epoch",
        AdapterError::ControlLocked(_) => "control_locked",
        AdapterError::TaintedSession { .. } => "tainted_session",
        AdapterError::StaleSnapshot { .. } => "stale_snapshot",
        AdapterError::PolicyDenied { code, .. } if code == "launch_rejected" => "launch_rejected",
        AdapterError::PolicyDenied { code, .. } => {
            goat2_phone::secure_fill_refusal_code(code).unwrap_or_else(|| policy_code(code))
        }
        AdapterError::Busy { code, .. } => {
            goat2_phone::transient_busy_code(code).unwrap_or("device_busy")
        }
        AdapterError::SecretScopeMismatch { .. } => "secret_scope_mismatch",
        AdapterError::DeviceNotFound(_) => "device_not_found",
        AdapterError::InvalidArgument(_) => "invalid_argument",
        AdapterError::Unimplemented(_) => "phone_unavailable",
        AdapterError::Transport(_) => return unknown_phone_error("transport_error"),
        _ => "phone_refused",
    };
    let (code, message, next_step) = static_refusal_info(raw);
    // TouchBegin may already have landed when TouchEnd was refused.
    let (message, next_step) = if default_effect.may_have_landed() {
        (
            "Phone input may have been delivered before the refusal.",
            UNCERTAIN_INPUT_STEP,
        )
    } else {
        (message, next_step)
    };
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, default_effect)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

#[cfg(test)]
#[path = "phone_engine_support_tests.rs"]
mod tests;
