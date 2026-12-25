//! Free helpers for input dispatch: cursor points, pass-through refusals and input replies.

use super::*;

pub(super) fn cua_pair(value: Option<&Value>) -> Option<(f64, f64)> {
    let val = value?;
    if let Some(arr) = val.as_array()
        && arr.len() >= 2
    {
        let x = arr[0].as_f64()?;
        let y = arr[1].as_f64()?;
        return (x.is_finite() && y.is_finite()).then_some((x, y));
    }
    let obj = val.as_object()?;
    let x = obj.get("x").and_then(Value::as_f64)?;
    let y = obj.get("y").and_then(Value::as_f64)?;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

pub(super) fn normalize_cua_window_point_with_basis(
    point: (f64, f64),
    bound: Option<&BoundWindow>,
    fallback_basis: Option<crate::cua::desktop::frames::Rect>,
) -> Option<AgentCursorPoint> {
    if !point.0.is_finite() || !point.1.is_finite() {
        return None;
    }
    let basis = bound
        .and_then(|b| {
            b.window_bounds
                .or(b.frames_basis)
                .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
        })
        .or(fallback_basis);
    let (w, h) = basis
        .filter(|r| r.w.is_finite() && r.h.is_finite() && r.w > 0.0 && r.h > 0.0)
        .map(|r| (r.w, r.h))
        .or_else(|| {
            bound
                .and_then(|b| b.latest_screenshot.as_ref())
                .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
                .map(|s| (s.pixel_width, s.pixel_height))
        })
        .unwrap_or((1280.0, 800.0));
    Some(AgentCursorPoint {
        fx: (point.0 / w).clamp(0.0, 1.0),
        fy: (point.1 / h).clamp(0.0, 1.0),
    })
}

pub(super) fn cua_element_cursor_point(
    token: &str,
    bound: Option<&BoundWindow>,
) -> Option<AgentCursorPoint> {
    let bound = bound?;
    let placed = bound.frames.as_ref()?.get(token).copied();
    let basis = bound
        .window_bounds
        .or(bound.frames_basis)
        .or_else(|| bound.latest_screenshot.as_ref().map(|s| s.basis));
    crate::cua::desktop::frames::aim_of(placed, basis)
        .map(|p| AgentCursorPoint { fx: p.fx, fy: p.fy })
}

pub(super) fn cua_basis_rect(value: &Value) -> Option<crate::cua::desktop::frames::Rect> {
    let b = value.as_object()?;
    let x = b.get("x").and_then(Value::as_f64)?;
    let y = b.get("y").and_then(Value::as_f64)?;
    let w = b
        .get("w")
        .or_else(|| b.get("width"))
        .and_then(Value::as_f64)?;
    let h = b
        .get("h")
        .or_else(|| b.get("height"))
        .and_then(Value::as_f64)?;
    (x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
        .then_some(crate::cua::desktop::frames::Rect { x, y, w, h })
}

pub(super) fn driver_cursor_config(
    driver: &CuaDriver,
    desired: &HostCursorConfig,
) -> HostCursorConfig {
    let mut config = desired.clone();
    if driver.helper_owns_overlay() {
        config.agent_cursor_enabled = false;
    }
    config
}

pub(super) fn cua_action_points(
    tool: &str,
    forwarded: &Map<String, Value>,
    window_point: Option<(f64, f64)>,
    bound: Option<&BoundWindow>,
    fallback_point: Option<AgentCursorPoint>,
) -> Vec<(AgentCursorPoint, bool)> {
    let is_window_points =
        forwarded.get("coordinate_space").and_then(Value::as_str) == Some("window_points");
    let forwarded_basis = forwarded.get("window_basis").and_then(cua_basis_rect);
    let normalize_window =
        |pt: (f64, f64)| normalize_cua_window_point_with_basis(pt, bound, forwarded_basis);
    let token_point = |key: &str| {
        forwarded
            .get(key)
            .and_then(Value::as_str)
            .and_then(|token| cua_element_cursor_point(token, bound))
    };
    let pixel_point = |x_key: &str, y_key: &str| -> Option<AgentCursorPoint> {
        let x = forwarded.get(x_key).and_then(Value::as_f64)?;
        let y = forwarded.get(y_key).and_then(Value::as_f64)?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        if is_window_points {
            return normalize_window((x, y));
        }
        if let Some(shot) = bound
            .and_then(|b| b.latest_screenshot.as_ref())
            .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
        {
            return Some(AgentCursorPoint {
                fx: (x / shot.pixel_width).clamp(0.0, 1.0),
                fy: (y / shot.pixel_height).clamp(0.0, 1.0),
            });
        }
        normalize_window((x, y))
    };

    if tool == "drag" {
        let from_pt = token_point("from_element")
            .or_else(|| token_point("source_element"))
            .or_else(|| {
                cua_pair(
                    forwarded
                        .get("from_point")
                        .or_else(|| forwarded.get("from")),
                )
                .and_then(normalize_window)
            })
            .or_else(|| pixel_point("from_x", "from_y"))
            .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
        let to_pt = token_point("to_element")
            .or_else(|| token_point("destination_element"))
            .or_else(|| {
                cua_pair(forwarded.get("to_point").or_else(|| forwarded.get("to")))
                    .and_then(normalize_window)
            })
            .or_else(|| pixel_point("to_x", "to_y"))
            .or_else(|| window_point.and_then(normalize_window))
            .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
        return vec![(from_pt, false), (to_pt, true)];
    }

    let resolved = window_point
        .and_then(normalize_window)
        .or_else(|| cua_pair(forwarded.get("window_point")).and_then(normalize_window))
        .or_else(|| token_point("element_token").or_else(|| token_point("element")))
        .or_else(|| pixel_point("x", "y"))
        .or(fallback_point)
        .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
    let acting = tool != "move_cursor";
    vec![(resolved, acting)]
}

pub(super) enum InputDispatch {
    Envelope(Value),
    PassThroughRefusal(AppReply),
    /// The driver answered with an inconclusive `unverifiable` or `partial` error
    /// (desktop/expected_change.rs). The caller returns `error` unless it proves the input's
    /// expected change from its own read.
    Ambiguous {
        envelope: Value,
        error: Box<ScreenRunError>,
    },
}

/// What to do after a `bring_to_front` the system took but the driver could not verify.
pub(super) fn unverified_activation_warning(reply: Option<&Value>, bound_window: u64) -> String {
    let focused = reply
        .and_then(|reply| reply.get("observed"))
        .and_then(|observed| observed.get("focused_window_id"))
        .and_then(Value::as_u64)
        .filter(|window| *window > 0 && *window != bound_window);
    let holder = match focused {
        Some(window) => format!("Window {window} has the keyboard focus"),
        None => "Another window may have the keyboard focus".to_owned(),
    };
    format!(
        "The app was asked to come to the front, but this window was not verified as focused. {holder}; an open sheet or dialog keeps it. observe() and finish or cancel that sheet or dialog before calling bringToFront() again."
    )
}

/// Only pre-dispatch Tier 2 refusals where nothing could have been committed may pass through
/// as a non-fatal `RefusedResult` (`Effect::NotSent`). Any error with `effect_started`,
/// `possible_commit`, or transport/generic failure codes (`downstream_failure`, `unknown_outcome`,
/// `unavailable`) MUST return `Err(AppError)`.
pub(crate) fn can_pass_through_refusal(
    tool: &str,
    envelope: &Value,
    forwarded: &Value,
    error: &ScreenRunError,
) -> bool {
    if error.effect_started
        || error.safety.as_ref().is_some_and(|s| s.possible_commit)
        || driver_outcome_safety(Some(tool), envelope, Some(forwarded)).possible_commit
        || matches!(
            error.code,
            "downstream_failure" | "unknown_outcome" | "unavailable"
        )
    {
        return false;
    }
    let raw_code = driver_refusal_code(envelope);
    classify_refusal_tier(raw_code, error.code) == RefusalTier::PassThrough
}

/// The `nextCall` of a Tier 2 refusal: the driver's structured call projected onto the safe cell
/// whitelist, else the host guidance's call. For codes where re-reading the window cannot help
/// (`window_not_key`: a read does not make the window key), the host guidance's call wins.
fn refusal_next_call(
    raw_code: &str,
    envelope: &Value,
    guidance_next_call: Option<&'static str>,
) -> Option<&'static str> {
    let driver_next_call = project_safe_next_call(driver_structured_payload(envelope));
    if crate::cua::refusal_routing::host_next_call_preferred(raw_code) {
        guidance_next_call.or(driver_next_call)
    } else {
        driver_next_call.or(guidance_next_call)
    }
}

/// Builds a non-fatal Tier 2 Pass-Through `AppReply` (`category: "refused"`, `recoverable: true`,
/// `effect: Effect::NotSent`) carrying a PII-zero `SafeRefusalCode`, host-cataloged static hint,
/// and optional whitelisted `nextCall` / `playbook` / `retryAfterMs`.
pub(super) fn refused_app_reply(envelope: &Value, error: &ScreenRunError) -> AppReply {
    let raw_code = driver_refusal_code(envelope)
        .or(error.detail.as_deref())
        .unwrap_or(error.code);
    let safe_code = SafeRefusalCode::parse_or_unknown(raw_code);
    let (guidance, sub_reason) = refusal_guidance_and_detail(raw_code, envelope);
    let recovery_action = match error.recovery_action.unwrap_or(guidance.recovery_action) {
        RecoveryAction::Retry => RecoveryAction::Retry,
        // Tier 2 Pass-Through never returns `stop` or `ask_user` — continue & adapt by default.
        _ => RecoveryAction::UseDifferentTool,
    };
    let next_call = refusal_next_call(raw_code, envelope, guidance.next_call);
    let refusal_meta = driver_refusal_metadata(envelope);
    let retry_after_ms = driver_retry_after_ms(envelope)
        .or_else(|| refusal_meta.as_ref().and_then(|m| m.retry_after_ms));
    let mut refusal = json!({
        "recoverable": true,
        "effectStarted": false,
        "nothingSent": true,
        "code": error.code,
        "refusalCode": safe_code.as_str(),
        "recoveryAction": recovery_action.as_str(),
        "reason": guidance.reason,
        "nextStep": guidance.next_step,
    });
    if let Some(sub_reason) = sub_reason {
        refusal["detail"] = json!(sub_reason.as_str());
    }
    if let Some(meta) = refusal_meta {
        if let Some(driver_code) = meta.driver_code {
            refusal["driverCode"] = json!(driver_code);
        }
        if meta.human_yield {
            refusal["humanYield"] = json!(true);
        }
        if let Some(frontmost) = meta.frontmost {
            refusal["frontmost"] = json!(frontmost);
        }
        if let Some(window_scope) = meta.window_scope {
            refusal["windowScope"] = json!(window_scope);
        }
        if let Some(idle_ms) = meta.idle_ms {
            refusal["idleMs"] = json!(idle_ms);
        }
    }
    if let Some(next_call) = next_call {
        refusal["nextCall"] = json!(next_call);
    }
    if let Some(playbook) = guidance.playbook {
        refusal["playbook"] = json!(playbook);
    }
    if let Some(ms) = retry_after_ms {
        refusal["retryAfterMs"] = json!(ms);
    }
    if !error.candidate_windows.is_empty() {
        refusal["candidateWindows"] = json!(error.candidate_windows);
    }
    let body = json!({
        "category": "refused",
        "result": Value::Null,
        "warnings": Vec::<String>::new(),
        "evidence": error.evidence,
        "recovery_action": recovery_action.as_str(),
        "refusal": refusal,
    });
    AppReply {
        value: body,
        effect: Effect::NotSent,
        image: None,
    }
}

/// A Tier 2 refusal's static guidance and, for `save_panel_restricted`, the driver's sub-reason
/// token that becomes the refusal's `detail` (a known one picks its own guidance).
fn refusal_guidance_and_detail(
    raw_code: &str,
    envelope: &Value,
) -> (
    crate::cua::refusal_routing::PassThroughGuidance,
    Option<SafeRefusalCode>,
) {
    let sub_reason = crate::cua::save_panel_refusal::save_panel_sub_reason(
        Some(raw_code),
        driver_structured_payload(envelope),
    );
    let guidance = sub_reason
        .as_ref()
        .and_then(|sub| {
            crate::cua::save_panel_refusal::save_panel_sub_reason_guidance(sub.as_str())
        })
        .unwrap_or_else(|| pass_through_guidance(raw_code));
    (guidance, sub_reason)
}

/// Builds a clean Tier 2 Pass-Through refusal for background `type_text` when the driver reported
/// `keys_sent: false` (`not_editable` / `window_not_key`) and post-action readback proved no state
/// changed in the window (`#4436`).
pub(super) fn verified_type_text_refusal_reply(
    raw_code: &str,
    mut evidence: Vec<String>,
) -> AppReply {
    let code = if raw_code == "not_editable" {
        "not_editable"
    } else {
        "window_not_key"
    };
    let reason = if code == "not_editable" {
        "Target element is not editable or did not accept focus; nothing was sent."
    } else {
        "Target window is not the app's key window or did not accept focus; nothing was sent."
    };
    let unchanged = "observed:readback_unchanged".to_owned();
    if !evidence.contains(&unchanged) {
        evidence.push(unchanged);
    }
    evidence.truncate(16);
    let refusal = json!({
        "recoverable": true,
        "effectStarted": false,
        "nothingSent": true,
        "code": code,
        "refusalCode": code,
        "recoveryAction": RecoveryAction::UseDifferentTool.as_str(),
        "reason": reason,
        "nextStep": "Try background app.setValue(ref, text) first (zero focus steal) when AXTextArea/AXTextField supports AXValue, then verify via observe(); otherwise click the input or use bringToFront() + click + type.",
        "nextCall": "await app.setValue(ref, text)",
        "playbook": "electron-webview",
    });
    let body = json!({
        "category": "refused",
        "result": Value::Null,
        "warnings": Vec::<String>::new(),
        "evidence": evidence,
        "recovery_action": RecoveryAction::UseDifferentTool.as_str(),
        "refusal": refusal,
    });
    AppReply {
        value: body,
        effect: Effect::NotSent,
        image: None,
    }
}

pub(super) struct DriverEvidenceVia<'a> {
    pub(super) engine: &'a CuaAppEngine,
    pub(super) driver: &'a CuaDriver,
}

#[async_trait]
impl EvidenceDriver for DriverEvidenceVia<'_> {
    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>> {
        let reply = self
            .driver
            .call_envelope("list_windows", json!({"pid": pid}), instant_of(deadline_ms))
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail("stopped_by_person", "Stopped computer use.")));
        }
        Ok(reply.envelope)
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }
}

/// An input's reply from a pre-classified `DispatchResult` (after `without_unproven_close`,
/// `verify: true` window diffing, or `confirm_by_tree`).
pub(super) fn input_reply_from_result(
    tool: &str,
    reply: &Value,
    result: crate::cua::desktop::driver_replies::DispatchResult,
    window_point: Option<(f64, f64)>,
) -> AppReply {
    let possible_commit = driver_outcome_safety(Some(tool), reply, None).possible_commit;
    let effect = match result.category {
        DispatchCategory::Refused if !possible_commit => Effect::NotSent,
        DispatchCategory::Refused | DispatchCategory::Unverifiable => Effect::Unknown,
        _ => Effect::Started,
    };
    let value = crate::cua::desktop::target_points::annotate_pointer_value(
        result.value.as_ref(),
        window_point,
        Some(tool),
    )
    .or(result.value);
    let mut body = json!({
        "category": category_name(result.category),
        "result": value.unwrap_or(Value::Null),
        "warnings": result.warnings,
        "evidence": result.evidence,
    });
    if let (Some(map), Some(action)) = (body.as_object_mut(), result.recovery_action) {
        map.insert("recovery_action".into(), json!(action.as_str()));
    }
    if result.category == DispatchCategory::Refused && !possible_commit {
        let raw_code = driver_refusal_code(reply).unwrap_or("driver_refused");
        if classify_refusal_tier(Some(raw_code), "driver_refused") == RefusalTier::PassThrough {
            let safe_code = SafeRefusalCode::parse_or_unknown(raw_code);
            let (guidance, sub_reason) = refusal_guidance_and_detail(raw_code, reply);
            let action = match result.recovery_action.unwrap_or(guidance.recovery_action) {
                RecoveryAction::Retry => RecoveryAction::Retry,
                _ => RecoveryAction::UseDifferentTool,
            };
            let next_call = refusal_next_call(raw_code, reply, guidance.next_call);
            let mut refusal = json!({
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "driver_refused",
                "refusalCode": safe_code.as_str(),
                "recoveryAction": action.as_str(),
                "reason": guidance.reason,
                "nextStep": guidance.next_step,
            });
            if let Some(sub_reason) = sub_reason {
                refusal["detail"] = json!(sub_reason.as_str());
            }
            if let Some(next_call) = next_call {
                refusal["nextCall"] = json!(next_call);
            }
            if let Some(playbook) = guidance.playbook {
                refusal["playbook"] = json!(playbook);
            }
            if let Some(ms) = driver_retry_after_ms(reply) {
                refusal["retryAfterMs"] = json!(ms);
            }
            if let Some(map) = body.as_object_mut() {
                map.insert("refusal".into(), refusal);
            }
        }
    }
    AppReply {
        value: body,
        effect,
        image: None,
    }
}

/// An input's reply: the driver's verdict as the effect (refused = nothing sent, unverifiable =
/// unknown, else started), with pointer annotation.
pub(super) fn input_reply(tool: &str, reply: &Value, window_point: Option<(f64, f64)>) -> AppReply {
    let result = driver_result(tool, reply);
    input_reply_from_result(tool, reply, result, window_point)
}

/// Retires driver-held snapshots, screenshots, and element tokens after a driver replacement.
pub(super) fn retire_driver_reads(bound: &mut BoundWindow) {
    bound.browser_surface.clear();
    bound.observation_id = None;
    bound.snapshot_id = None;
    bound.diff_baseline = false;
    bound.full_observation_id = None;
    bound.structural_diff = false;
    bound.last_read_cut = false;
    bound.tree_read_at = None;
    bound.pages = None;
    bound.within_pages = None;
    bound.rows = None;
    bound.full_rows = None;
    bound.shown_tree = None;
    bound.last_tree = None;
    bound.delta_base = None;
    bound.ax_revision = None;
    bound.elements_by_token = None;
    bound.screenshots.clear();
    bound.latest_screenshot = None;
    bound.forget_last_screenshot();
    bound.points_stale = Some(crate::cua::desktop::target_points::PointsStale::Restart);
}

pub(super) fn category_name(category: DispatchCategory) -> &'static str {
    match category {
        DispatchCategory::Confirmed => "confirmed",
        DispatchCategory::Partial => "partial",
        DispatchCategory::Refused => "refused",
        DispatchCategory::SuspectedNoop => "suspected_noop",
        DispatchCategory::Unverifiable => "unverifiable",
    }
}
