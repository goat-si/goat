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
pub(super) const UNCERTAIN_INPUT_STEP: &str =
    "Do not repeat the input. Call phone.observe() in a new cell and verify what changed.";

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

/// Why an observation left the session tainted, as `taintReason` in its reply.
pub(super) fn taint_clear_reason(
    err: &goat2_phone::PhoneError,
    observation: &Value,
) -> &'static str {
    let password_field = observation.get("hasPasswordField") == Some(&Value::Bool(true))
        || observation
            .get("maskedRegions")
            .and_then(Value::as_array)
            .is_some_and(|regions| !regions.is_empty());
    match err {
        goat2_phone::PhoneError::StaleSnapshot { .. } => "stale_snapshot",
        err if err
            .to_string()
            .contains(goat2_phone::TAINT_CLEAR_REFUSED_CODE) =>
        {
            if password_field {
                "password_field_visible"
            } else {
                goat2_phone::TAINT_CLEAR_REFUSED_CODE
            }
        }
        _ => "taint_clear_failed",
    }
}

pub(super) fn policy_code(code: &str) -> &str {
    match code {
        "hard_denied_app"
        | "blocked_bundle"
        | "blocked_url_scheme"
        | "invalid_url"
        | "url_handler_blocked"
        | "clipboard_scope_denied"
        | "clipboard_unsupported"
        | "screen_context_mismatch"
        | "secure_screen_detected"
        | "secure_element_blocked"
        | "secure_field_requires_fill_secret"
        | "control_disabled"
        | "control_lock_denied"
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
        | "input_injector_busy"
        | "input_injector_unavailable"
        | "operator_only"
        | "ax_timeout"
        | "developer_mode_disabled"
        | "developer_mode_required"
        | "ddi_not_mounted"
        | "hid_unavailable"
        | "tunnel_unavailable"
        | "accessibility_unavailable"
        | "screen_capture_unavailable"
        | "dex_not_bundled"
        | "screenshot_consent"
        | "surface_metadata_invalid"
        | "coord_space_uncalibrated"
        | "wait_auth_required"
        | "scroll_ref_unsupported"
        | "scroll_not_found"
        | "scroll_max_swipes_reached"
        | "scroll_at_edge"
        | "scroll_keyboard_occludes_surface"
        | "keyboard_occludes_target"
        | "device_locked"
        | "secure_screen_active"
        | "device_lock_state_unknown"
        | "foreground_unknown"
        | "active_call_in_progress"
        | "incoming_call_active"
        | "target_covered"
        | "target_disabled"
        | "screen_not_readable"
        | "protected_surface"
        | "approval_prompt_blocked"
        | "target_obscured_by_ime"
        | "driver_not_sent"
        | "input_gesture_cancelled"
        | "target_not_visible"
        | "occluded_by_higher_window"
        | "stale_node"
        | "target_node_not_found"
        | "ambiguous_after_ax_reconnect"
        | "background_hid_unavailable"
        | "partial_touch_injection_refused"
        | "client_disconnected"
        | "secret_handle_required"
        | "window_offscreen_transition"
        | "window_not_ready"
        | "uiautomation_connect_failed"
        | "deadline_exceeded" => code,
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
                        .filter(|s| !s.is_empty())
                        .or_else(|| goat2_phone::extract_embedded_policy_subcode(&receipt.detail))
                        .unwrap_or_default(),
                ),
                Some("driver_not_sent") if receipt.verdict == CommandVerdict::Refused => {
                    goat2_phone::extract_driver_not_sent_code(&receipt.detail)
                        .unwrap_or("driver_not_sent")
                }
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
            if raw == "launch_rejected" {
                let reason = receipt.detail.get("reason").and_then(Value::as_str);
                return Err(super::refusals::launch_rejected_refusal(
                    reason,
                    Effect::NotSent,
                ));
            }
            Err(super::refusals::surface_refusal(raw, &receipt.detail))
        }
        (CommandVerdict::Refused, ActionEffect::Done)
            if receipt.error_code.as_deref()
                == Some(goat2_phone::KEYBOARD_OCCLUDES_TARGET_CODE) =>
        {
            Err(super::refusals::surface_refusal(
                goat2_phone::KEYBOARD_OCCLUDES_TARGET_CODE,
                &receipt.detail,
            )
            .with_effect(Effect::Started))
        }
        (CommandVerdict::Refused, ActionEffect::Done) => {
            Err(unknown_phone_error("refused_after_done"))
        }
    }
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

pub(super) fn summary_has_lock_for(summary: &Value, device_id: &str) -> bool {
    if summary.get("lock").is_some_and(Value::is_object) {
        return true;
    }
    match summary.get("locks") {
        Some(Value::Array(items)) => items.iter().any(|item| {
            item.get("deviceId")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(device_id))
        }),
        Some(Value::Object(map)) => map.iter().any(|(key, entry)| {
            key.eq_ignore_ascii_case(device_id)
                || entry
                    .get("deviceId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.eq_ignore_ascii_case(device_id))
        }),
        _ => false,
    }
}

pub(super) fn summary_lock_is_paused(summary: &Value, device_id: &str) -> bool {
    if summary
        .get("lock")
        .and_then(|l| l.get("paused"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return true;
    }
    match summary.get("locks") {
        Some(Value::Array(items)) => items.iter().any(|item| {
            item.get("deviceId")
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case(device_id))
                && item.get("paused").and_then(Value::as_bool) == Some(true)
        }),
        Some(Value::Object(map)) => map.iter().any(|(key, entry)| {
            let matches = key.eq_ignore_ascii_case(device_id)
                || entry
                    .get("deviceId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.eq_ignore_ascii_case(device_id));
            matches && entry.get("paused").and_then(Value::as_bool) == Some(true)
        }),
        _ => false,
    }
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
                    let matches = key.eq_ignore_ascii_case(device_id)
                        || entry
                            .get("deviceId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| id.eq_ignore_ascii_case(device_id));
                    if matches {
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

pub(super) fn strip_android_transport_prefix(requested: &str) -> Option<&str> {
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

#[cfg(test)]
#[path = "phone_engine_support_tests.rs"]
mod tests;
