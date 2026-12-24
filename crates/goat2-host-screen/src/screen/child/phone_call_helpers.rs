//! Label formatting, taint summary sanitization, and cursor phase guards for phone calls.

use super::*;
use crate::screen::phone_port::PhoneMethod;

pub(super) fn safe_phone_platform_label(platform: Option<&str>) -> Option<&'static str> {
    match platform?.trim().to_ascii_lowercase().as_str() {
        "ios" | "iphone" | "ipad" | "ipados" | "ios_simulator" => Some("iPhone"),
        "android" | "android_emulator" => Some("Android"),
        _ => None,
    }
}

pub(super) fn safe_phone_device_label(value: &Value) -> Option<String> {
    let device = value.get("device");
    let raw_name = device
        .and_then(|d| d.get("name"))
        .and_then(Value::as_str)
        .and_then(|s| goat2_contracts::validate_safe_cell_title_str(Some(s)))
        .filter(|s| !s.contains(['/', '\\']))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if raw_name.is_some() {
        return raw_name;
    }
    let platform = device
        .and_then(|d| d.get("platform"))
        .and_then(Value::as_str)
        .or_else(|| value.get("platform").and_then(Value::as_str));
    safe_phone_platform_label(platform).map(str::to_owned)
}

/// Builds a strictly PII-free summary of a `phone_batch` that ended in `Effect::Unknown`
/// (`taint_abort`): only step index, closed method name, verdict, effect, and bounded
/// [`screen::phone_port::SafeRefusalCode`] tokens are preserved.
pub(super) fn sanitize_phone_batch_taint_summary(value: &Value) -> Option<Value> {
    use screen::phone_port::SafeRefusalCode;

    let steps = value.get("steps")?.as_array()?;
    let sanitized_steps: Vec<Value> = steps
        .iter()
        .take(goat2_contracts::remote_phone::REMOTE_PHONE_BATCH_MAX_STEPS)
        .map(|step| {
            let step_index = step.get("stepIndex").and_then(Value::as_u64).unwrap_or(0);
            let method = step
                .get("method")
                .and_then(Value::as_str)
                .filter(|m| {
                    goat2_contracts::remote_phone::RemotePhoneBatchStep::from_wire(m).is_some()
                })
                .unwrap_or("unknown");
            let verdict = match step.get("verdict").and_then(Value::as_str) {
                Some("confirmed") => "confirmed",
                Some("delivered") => "delivered",
                Some("refused") => "refused",
                _ => "unverifiable",
            };
            let effect = match step.get("effect").and_then(Value::as_str) {
                Some("not_sent") => "not_sent",
                Some("started") => "started",
                _ => "unknown",
            };
            let code = step
                .get("code")
                .and_then(Value::as_str)
                .map(|c| SafeRefusalCode::parse_or_unknown(c).as_str().to_owned());
            let mut obj = serde_json::Map::new();
            obj.insert("stepIndex".into(), json!(step_index));
            obj.insert("method".into(), json!(method));
            obj.insert("verdict".into(), json!(verdict));
            obj.insert("effect".into(), json!(effect));
            if let Some(code) = code {
                obj.insert("code".into(), json!(code));
            }
            Value::Object(obj)
        })
        .collect();
    Some(json!({
        "halted": true,
        "haltedAtStep": value.get("haltedAtStep").and_then(Value::as_u64),
        "completedSteps": value.get("completedSteps").and_then(Value::as_u64).unwrap_or(0),
        "totalSteps": value.get("totalSteps").and_then(Value::as_u64).unwrap_or(0),
        "steps": sanitized_steps,
    }))
}

#[allow(clippy::too_many_arguments)] // -- internal helper extracting phone cursor guard setup from on_phone_call
pub(super) fn prepare_phone_cursor_guard(
    cursor_phases: Option<&crate::cursor::ScreenCursorPhases>,
    bindings: &std::sync::Arc<std::sync::Mutex<Bindings>>,
    phone_device_id: Option<&str>,
    phone_cursor_target: Option<&crate::cursor::ScreenTargetRef>,
    method: PhoneMethod,
    args: &Value,
    cell_id: &str,
    call_id: u64,
) -> Option<crate::cursor::HostCallGuard> {
    let phases = cursor_phases?;
    if screen::phone_cursor::is_privacy_or_control_excluded(method) {
        match method {
            PhoneMethod::PhoneFillSecret
            | PhoneMethod::PhoneFillLogin
            | PhoneMethod::PhoneWaitAuth
            | PhoneMethod::PhoneClipboard => {
                if let Some(dev_id) = phone_device_id {
                    bindings
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .phone_cursor_cache
                        .purge_device(dev_id);
                }
                if let Some(target_ref) = phone_cursor_target {
                    phases.paused(target_ref, crate::cursor::CursorHideReason::Private);
                }
            }
            PhoneMethod::PhoneReleaseControl | PhoneMethod::PhoneReleaseHid => {
                if let Some(target_ref) = phone_cursor_target {
                    phases.paused(target_ref, crate::cursor::CursorHideReason::Takeover);
                }
            }
            PhoneMethod::PhoneEmergencyStop => {
                let stop_all = args.get("all").and_then(Value::as_bool) == Some(true)
                    || phone_cursor_target.is_none();
                if stop_all {
                    let phone_targets: Vec<crate::cursor::ScreenTargetRef> = {
                        let mut table = bindings.lock().unwrap_or_else(|p| p.into_inner());
                        table.phone_cursor_cache.clear();
                        table
                            .cursor_targets
                            .iter()
                            .filter(|t| t.kind == crate::cursor::ScreenTargetKind::Phone)
                            .cloned()
                            .collect()
                    };
                    for target_ref in &phone_targets {
                        phases.paused(target_ref, crate::cursor::CursorHideReason::Takeover);
                    }
                } else {
                    if let Some(dev_id) = phone_device_id {
                        bindings
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .phone_cursor_cache
                            .purge_device(dev_id);
                    }
                    if let Some(target_ref) = phone_cursor_target {
                        phases.paused(target_ref, crate::cursor::CursorHideReason::Takeover);
                    }
                }
            }
            _ => {}
        }
        return None;
    }

    let (Some(action), Some(target_ref), Some(dev_id)) = (
        screen::phone_cursor::phone_call_action(method),
        phone_cursor_target,
        phone_device_id,
    ) else {
        return None;
    };
    bindings
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .record_cursor_target(target_ref.clone());
    let call_key = crate::cursor::CallKey::Text(format!("{cell_id}\0{call_id}"));
    let guard = phases.track_with_action(target_ref, call_key, Some(action));
    {
        let table = bindings.lock().unwrap_or_else(|p| p.into_inner());
        screen::phone_cursor::emit_phone_action_cursor(
            phases,
            &table.phone_cursor_cache,
            target_ref,
            dev_id,
            method,
            args,
        );
    }
    Some(guard)
}

#[allow(clippy::too_many_arguments)] // -- internal helper extracting phone batch cursor hook setup from on_phone_call
pub(super) fn prepare_phone_batch_cursor_hook(
    method: PhoneMethod,
    phone_is_remote: bool,
    cursor_phases: Option<&crate::cursor::ScreenCursorPhases>,
    bindings: &std::sync::Arc<std::sync::Mutex<Bindings>>,
    phone_cursor_target: Option<&crate::cursor::ScreenTargetRef>,
    phone_device_id: Option<&str>,
    cell_id: &str,
    call_id: u64,
) -> Option<screen::phone_port::PhoneCursorBatchHook> {
    if method != PhoneMethod::PhoneBatch || phone_is_remote {
        return None;
    }
    let (Some(phases), Some(target_ref), Some(dev_id)) =
        (cursor_phases, phone_cursor_target, phone_device_id)
    else {
        return None;
    };
    Some(screen::phone_cursor::make_batch_cursor_hook(
        phases.clone(),
        std::sync::Arc::clone(bindings),
        target_ref.clone(),
        dev_id.to_owned(),
        cell_id.to_owned(),
        call_id,
    ))
}

pub(super) fn apply_phone_error_cursor_hide(
    error: &screen::phone_port::PhoneError,
    bindings: &std::sync::Arc<std::sync::Mutex<Bindings>>,
    cursor_phases: Option<&crate::cursor::ScreenCursorPhases>,
    phone_device_id: Option<&str>,
    phone_cursor_target: Option<&crate::cursor::ScreenTargetRef>,
) {
    let Some((reason, purge)) = screen::phone_cursor::hide_reason_for_error_code(error.code())
        .or_else(|| {
            error
                .raw_code()
                .and_then(|c| screen::phone_cursor::hide_reason_for_error_code(c.as_str()))
        })
        .or_else(|| {
            error
                .detail()
                .and_then(|c| screen::phone_cursor::hide_reason_for_error_code(c.as_str()))
        })
    else {
        return;
    };
    if purge && let Some(dev_id) = phone_device_id {
        bindings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .phone_cursor_cache
            .purge_device(dev_id);
    }
    if let (Some(phases), Some(target_ref)) = (cursor_phases, phone_cursor_target) {
        phases.paused(target_ref, reason);
    }
}

/// Why a finished batch must hide the agent's cursor, and whether its cached geometry goes too: the
/// refusal that halted it, or the one its closing observation met.
pub(super) fn batch_hide_reason(value: &Value) -> Option<(crate::cursor::CursorHideReason, bool)> {
    let code = |holder: Option<&Value>, key: &str| {
        holder
            .and_then(|h| h.get(key))
            .and_then(Value::as_str)
            .and_then(screen::phone_cursor::hide_reason_for_error_code)
    };
    let closing = code(value.get("finalObserve"), "code");
    if closing.is_some() || value.get("halted").and_then(Value::as_bool) != Some(true) {
        return closing;
    }
    let last_step = value
        .get("steps")
        .and_then(Value::as_array)
        .and_then(|steps| steps.last());
    code(value.get("refusal"), "code")
        .or_else(|| code(Some(value), "haltReason"))
        .or_else(|| code(last_step, "code"))
        .or_else(|| code(last_step, "detail"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cursor::CursorHideReason;

    #[test]
    fn a_private_closing_observation_hides_the_cursor_like_a_halted_step() {
        for (code, reason) in [
            ("secure_screen_detected", CursorHideReason::Private),
            ("privacy_curtain_active", CursorHideReason::Private),
            ("device_locked", CursorHideReason::ScreenLocked),
        ] {
            let closing = json!({ "halted": false, "finalObserve": { "code": code }, "steps": [] });
            assert_eq!(batch_hide_reason(&closing), Some((reason, true)), "{code}");
            let halted = json!({ "halted": true, "refusal": { "code": code }, "steps": [] });
            assert_eq!(batch_hide_reason(&halted), Some((reason, true)), "{code}");
        }
        for quiet in [
            json!({ "halted": false, "steps": [], "finalObservation": {} }),
            json!({ "halted": false, "finalObserve": { "skipped": "return_budget" } }),
            json!({ "halted": true, "refusal": { "code": "assertion_failed" }, "steps": [] }),
        ] {
            assert_eq!(batch_hide_reason(&quiet), None, "{quiet}");
        }
    }
}
