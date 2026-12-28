use super::*;

/// A JavaScript number as a template literal prints it, for the safe integers v1 prints.
pub(super) fn js_integer(value: f64) -> String {
    format!("{}", value as i64)
}
pub(super) fn safe_integer(value: Option<&Value>) -> Option<f64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}

pub(super) fn classify_driver_error(
    reply: &Value,
    tool: Option<&str>,
    args: Option<&Value>,
) -> Option<ScreenRunError> {
    let result = object(reply.get("result"));
    let structured = driver_payload(reply);
    let nested = string(get(object(get(structured, "refusal")), "code"));
    let outer = string(get(structured, "code"));
    let evidence = driver_reply_evidence(tool, reply, args);
    if evidence.successful_read {
        return None;
    }
    let terminal_code = evidence.terminal.map(|t| t.code());
    let driver_code = terminal_code.or(nested).or(outer);
    let safety = if evidence.effect_started && evidence.terminal.is_some() {
        terminal_failure(
            TerminalState {
                reason: evidence.terminal,
                possible_commit: true,
            },
            "list_apps",
            Some(&Value::Object(Map::new())),
            true,
        )
        .and_then(|e| e.safety)
    } else {
        None
    };
    let said = if terminal_code.is_some() && terminal_code != nested.or(outer) {
        None
    } else {
        refusal_text(result, structured)
    };
    if let Some(terminal) = terminal_code {
        let default = if terminal == "screen_locked" {
            "The screen is locked; stop until the person unlocks it."
        } else {
            "The person stopped computer use; do not retry this turn."
        };
        let mut error = fail(terminal, said_or(&said, default));
        error.effect_started = evidence.effect_started;
        error.safety = safety;
        return Some(with_refusal(error, structured));
    }
    let status = reply.get("status").and_then(Value::as_str);
    if status == Some("not_started") && effect_is(structured, "unverifiable") {
        let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
        error.effect_started = true;
        return Some(error);
    }
    if status == Some("unknown_outcome") {
        let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
        error.effect_started = true;
        return Some(error);
    }
    // A call outside GOAT's manifest, refused by GOAT's proxy or by the driver (typed outside_manifest,
    // naming the manifest, or a bounded resource): its words say what to do, never a permission to ask
    // for. The driver's own denial must not have run.
    let may_have_run = || -> bool { driver_outcome_safety(tool, reply, args).possible_commit };
    let detail_outside =
        get(structured, "detail").and_then(Value::as_str) == Some("outside_manifest");
    let driver_manifest_denial = (driver_code == Some("bounded_resource_outside_manifest")
        || (driver_code == Some("permission_denied")
            && (detail_outside || names_manifest(result, structured))))
        && (effect_undefined(structured) || effect_is(structured, "refused"));
    if (detail_outside && effect_undefined(structured) && driver_code.is_none())
        || (driver_manifest_denial && !may_have_run())
    {
        return Some(with_refusal(fail_said("unsupported", &said), structured));
    }
    let explicit_human_yield = driver_code == Some("human_yield")
        || get_bool_field(structured, &["human_yield", "humanYield"]) == Some(true);
    if (explicit_human_yield || driver_code.is_some_and(|c| USER_TYPING_REFUSAL_CODES.contains(&c)))
        && (effect_undefined(structured) || effect_is(structured, "refused"))
    {
        let retry = match get(object(get(structured, "refusal")), "retry_after_ms") {
            Some(v) if !v.is_null() => Some(v),
            _ => get(structured, "retry_after_ms")
                .or_else(|| get(object(get(structured, "refusal")), "retryAfterMs"))
                .or_else(|| get(structured, "retryAfterMs")),
        };
        let delay = match safe_integer(retry).filter(|n| *n >= 0.0) {
            Some(n) => format!("{} ms", js_integer(n)),
            None => "the suggested delay".to_owned(),
        };
        let code = if explicit_human_yield {
            "human_yield"
        } else {
            "user_interacting"
        };
        let mut error = with_refusal(
            fail(code, format!("Wait {delay} then observe before acting.")),
            structured,
        );
        if error.detail.is_none() {
            let preserved = get_str_field(structured, &["driverCode", "driver_code"])
                .or(driver_code)
                .unwrap_or(code);
            error.detail = Some(SafeRefusalCode::parse_or_unknown(preserved).into_string());
        }
        error.refused = Some("targetRefused");
        error.recovery_action = Some(RecoveryAction::Retry);
        return Some(error);
    }
    // GOAT refused before the driver: keep its reason so the receipt says why.
    if status == Some("not_started") {
        if driver_code == Some(NOT_RESPONDING) {
            let mut error = with_refusal(fail_said(NOT_RESPONDING, &said), structured);
            error.detail = Some(NOT_RESPONDING.to_owned());
            return Some(error);
        }
        return Some(with_refusal(fail_said("unavailable", &said), structured));
    }
    // The bound window closed before the call ran: binding again is the way on. An input the
    // driver says may already have acted keeps that below.
    if !effect_is(structured, "unverifiable")
        && (refusal_code(structured) == Some("window_id_not_found")
            || (tool == Some("get_window_state")
                && matches!(
                    refusal_code(structured),
                    Some("window_gone" | "WindowNotFound" | "window_not_found")
                )))
    {
        let mut error = fail(
            "target_missing",
            "That window is closed; pick one from screen.discover().",
        );
        if let Some(id) = args
            .and_then(|a| a.get("window_id"))
            .and_then(Value::as_u64)
        {
            error.next_step = super::super::gone_hint::closed_window_step(id);
        }
        error.detail = Some("window_gone".to_owned());
        return Some(error);
    }
    // The lease proxy's rule: the driver's own refusal; an explicit other effect wins over a status.
    if let Some(record) = structured
        && (if record.get("effect").is_none() {
            record.get("status").and_then(Value::as_str) == Some("refused")
        } else {
            record.get("effect").and_then(Value::as_str) == Some("refused")
        })
    {
        let code = refusal_code(structured);
        if let Some(lifted) = linux_lifted_code(structured) {
            return Some(classify_linux_lifted_refusal(lifted, structured));
        }
        if matches!(
            code,
            None | Some("background_unavailable" | "foreground_unavailable")
        ) && is_hyprland_plugin_abi_prose(said.as_deref())
        {
            return Some(classify_linux_lifted_refusal(
                HYPRLAND_PLUGIN_ABI_CODE,
                structured,
            ));
        }
        if matches!(code, Some("desktop_busy" | "desktop_lease_unavailable")) {
            let next = if code == Some("desktop_busy") {
                "Another driver session is using the desktop input; nothing was sent. Wait a moment, observe again, then act.".to_owned()
            } else {
                format!(
                    "{}; nothing was sent. Wait a moment, observe again, then act.",
                    said.as_deref()
                        .unwrap_or("The desktop input lease could not be checked")
                )
            };
            return Some(with_refusal(fail("unavailable", next), structured));
        }
        if matches!(
            code,
            Some(
                "window_geometry_changed"
                    | "capture_frame_mismatch"
                    | "capture_not_found"
                    | "capture_expired"
                    | "capture_generation_mismatch"
                    | "capture_target_mismatch"
                    | "capture_action_refused"
            )
        ) {
            return Some(with_refusal(
                fail(
                    "stale_reference",
                    "The window moved or resized since it was read; observe again and use the new { window: [x, y] } window points (or [x, y] pixels from a new screenshot).",
                ),
                structured,
            ));
        }
        if code == Some("stale_basis") {
            let reason = string(get(object(get(structured, "refusal")), "reason"))
                .or_else(|| string(get(structured, "reason")))
                .unwrap_or("unknown");
            if reason == "no_proven_origin" {
                return Some(with_refusal(
                    fail(
                        "unsupported",
                        "This desktop cannot prove where the window is, so screenshot pixels cannot be clicked; pass an element number from observe(). Nothing was sent.",
                    ),
                    structured,
                ));
            }
            return Some(with_refusal(
                fail(
                    "stale_reference",
                    format!(
                        "The window moved, resized or changed scale since that screenshot ({}); take a new screenshot and click its [x, y] pixels. Nothing was sent.",
                        utf16_prefix(reason, 80)
                    ),
                ),
                structured,
            ));
        }
        if code == Some("background_unavailable") {
            let mut error = with_refusal(
                fail(
                    "unsupported",
                    said_or(
                        &said,
                        "This window does not take background input; use another element or the keyboard.",
                    ),
                ),
                structured,
            );
            error.refused = Some("backgroundUnavailable");
            return Some(error);
        }
        if code == Some("foreground_unavailable") {
            return Some(with_refusal(
                fail(
                    "unavailable",
                    said_or(&said, "The window could not be brought to the front."),
                ),
                structured,
            ));
        }
        if let Some(typed) = classify_pre_dispatch_refusal_code(code, &said, structured) {
            return Some(typed);
        }
        let invalid_coord = matches!(
            code,
            Some(
                "invalid_arguments"
                    | "point_outside_window"
                    | "point_outside_desktop"
                    | "capture_coordinate_invalid"
                    | "capture_id_invalid"
            )
        );
        let failure = if invalid_coord {
            "invalid_argument"
        } else if code == Some("stale_element_token") {
            "stale_reference"
        } else if code == Some("permission_denied") {
            "permission_denied"
        } else {
            // Tier 2 Pass-Through default: NEVER collapse unknown/operational driver refusals
            // into OS `permission_denied`.
            "driver_refused"
        };
        let mut error = with_refusal(fail_said(failure, &said), structured);
        if failure == "driver_refused" {
            if error.detail.is_none()
                && let Some(raw) = code
            {
                error.detail = Some(SafeRefusalCode::parse_or_unknown(raw).into_string());
            }
            if error.recovery_action.is_none() {
                error.recovery_action = Some(clamp_recovery_action(
                    Some("refused"),
                    false,
                    raw_recovery_action(structured),
                    code,
                ));
            }
        }
        return Some(error);
    }
    if get(result, "isError") == Some(&Value::Bool(true)) || reply.get("error").is_some() {
        if effect_is(structured, "unverifiable") {
            let mut error = fail("unknown_outcome", OBSERVE_AND_RETRY);
            error.effect_started = true;
            return Some(error);
        }
        if effect_undefined(structured)
            && !may_have_run()
            && let Some(typed) = classify_pre_dispatch_refusal_code(driver_code, &said, structured)
        {
            return Some(typed);
        }
        if effect_undefined(structured)
            && !may_have_run()
            && (linux_lifted_code(structured) == Some(HYPRLAND_PLUGIN_ABI_CODE)
                || (matches!(
                    driver_code,
                    None | Some("background_unavailable" | "foreground_unavailable")
                ) && is_hyprland_plugin_abi_prose(said.as_deref())))
        {
            return Some(classify_linux_lifted_refusal(
                HYPRLAND_PLUGIN_ABI_CODE,
                structured,
            ));
        }
        // An effect of "refused" never gets here: the refused branch above answers it.
        if effect_undefined(structured)
            && driver_code == Some("permission_denied")
            && !may_have_run()
        {
            return Some(with_refusal(
                fail(
                    "permission_denied",
                    said_or(
                        &said,
                        "The driver refused permission; read the receipt and request the required admission.",
                    ),
                ),
                structured,
            ));
        }
        if effect_undefined(structured)
            && !may_have_run()
            && let Some(raw) = driver_code
            && raw != "unknown_outcome"
        {
            let mut error = with_refusal(fail_said("driver_refused", &said), structured);
            if error.detail.is_none() {
                error.detail = Some(SafeRefusalCode::parse_or_unknown(raw).into_string());
            }
            if error.recovery_action.is_none() {
                error.recovery_action = Some(clamp_recovery_action(
                    Some("refused"),
                    false,
                    raw_recovery_action(structured),
                    Some(raw),
                ));
            }
            return Some(error);
        }
        // A denied desktop portal (pinned Linux driver): prose only, no code. Nothing was captured
        // or sent, and only the person can grant it.
        if effect_undefined(structured)
            && driver_code.is_none()
            && !may_have_run()
            && is_linux_portal_denial(said.as_deref())
            && let Some(typed) = classify_pre_dispatch_refusal_code(
                Some("portal_consent_required"),
                &said,
                structured,
            )
        {
            return Some(typed);
        }
        let mut error = with_refusal(fail_said("downstream_failure", &said), structured);
        let explicit_started_effect = matches!(
            get(structured, "effect").and_then(Value::as_str),
            Some("partial" | "confirmed" | "suspected_noop")
        );
        let rpc_marked_possible_commit = reply
            .get("error")
            .and_then(|e| e.get("data"))
            .and_then(|d| d.get("safety"))
            .and_then(|s| s.get("possibleCommit"))
            == Some(&Value::Bool(true));
        if explicit_started_effect || rpc_marked_possible_commit {
            let outcome_safety = driver_outcome_safety(tool, reply, args);
            if outcome_safety.possible_commit {
                error.effect_started = true;
                error.safety = Some(outcome_safety);
            }
        }
        return Some(error);
    }
    None
}
