//! Building the desktop request for the navigation, observe, input and wait tab methods.
use super::*;
use crate::screen::child::tab_call::classify_tab_press_key_clipboard_chord;
use goat2_contracts::screen_relay::{ScreenTabDragPath, ScreenTabDragSteps, ScreenTabObserveQuery};

/// The longest a key or a button stays down.
const MAX_HOLD_MS: u32 = 10_000;

/// How long the input stays down. `alone`: nothing else of the call rules a hold out.
fn hold_ms(args: &Value, alone: bool) -> Result<Option<u32>, (Value, bool)> {
    match parse_u32_opt(args.get("holdMs")) {
        Ok(None) => Ok(None),
        Ok(Some(ms)) if alone && (1..=MAX_HOLD_MS).contains(&ms) => Ok(Some(ms)),
        _ => Err((
            invalid_arg(
                "holdMs must be a whole number from 1 to 10000, and goes with one press only; nothing was sent.",
                "Leave out count and checked, and do not hold a copy, cut or paste key.",
            ),
            false,
        )),
    }
}

/// The request for one of the navigation, observe, input and wait methods on a resolved tab.
/// `Err` carries the refusal reply when an argument is invalid (nothing was sent).
#[allow(clippy::too_many_arguments)] // reason: the call arguments plus the call_impl locals the request sets
pub(super) fn input_request(
    method: TabMethod,
    args: &Value,
    ctx: &TabCallCtx<'_>,
    tab_ref: &ScreenTabRef,
    url: &dyn Fn() -> Option<ScreenRelayUrl>,
    bad_url: &dyn Fn() -> Value,
    wants_observe_screenshot: bool,
    annotate_marks: &mut bool,
    observe_meta: &mut Option<ObserveMeta>,
) -> Result<ScreenTabRequest, (Value, bool)> {
    Ok(match method {
        TabMethod::Navigate => match url() {
            Some(url) => ScreenTabRequest::Navigate {
                tab_ref: tab_ref.clone(),
                url,
            },
            None => return Err((bad_url(), false)),
        },
        TabMethod::Back | TabMethod::Forward => ScreenTabRequest::History {
            tab_ref: tab_ref.clone(),
            direction: if method == TabMethod::Back {
                ScreenTabHistoryDirection::Back
            } else {
                ScreenTabHistoryDirection::Forward
            },
        },
        TabMethod::Close => ScreenTabRequest::Close {
            tab_ref: tab_ref.clone(),
            by_person: None,
        },
        TabMethod::Observe => {
            let Ok(limits) = parse_observe_limits(args, ctx.return_bytes) else {
                return Err((
                    invalid_arg(
                        "observe limits must use non-negative integer elements and totalChars; nothing was sent.",
                        "Omit limits or pass non-negative integer totalChars / elements.",
                    ),
                    false,
                ));
            };
            let Ok(interactive_only) = parse_bool_opt(args.get("interactiveOnly")) else {
                return Err((
                    invalid_arg(
                        "interactiveOnly must be a boolean; nothing was sent.",
                        "Pass interactiveOnly: true or false.",
                    ),
                    false,
                ));
            };
            let Ok(full_page) = parse_bool_opt(args.get("fullPage")) else {
                return Err((
                    invalid_arg(
                        "fullPage must be a boolean; nothing was sent.",
                        "Pass fullPage: true or false.",
                    ),
                    false,
                ));
            };
            let Ok(compact) = parse_bool_opt(args.get("compact")) else {
                return Err((
                    invalid_arg(
                        "compact must be a boolean; nothing was sent.",
                        "Pass compact: true or false.",
                    ),
                    false,
                ));
            };
            // The short way to ask for both filters. One given beside it wins.
            let short = compact == Some(true);
            let interactive_only = interactive_only.or(short.then_some(true));
            let full_page = full_page.or(short.then_some(false));
            let scope_raw = match (args.get("scope"), args.get("selector")) {
                (Some(s), Some(sel)) if s != sel => {
                    return Err((
                        invalid_arg(
                            "Pass either scope or selector, not conflicting values; nothing was sent.",
                            "Pass a single CSS selector in scope or selector.",
                        ),
                        false,
                    ));
                }
                (Some(s), _) | (None, Some(s)) => Some(s),
                (None, None) => None,
            };
            let scope = match scope_raw {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelaySelector::new) {
                    Some(sel) => Some(sel),
                    None => {
                        return Err((
                            invalid_arg(
                                "scope/selector must be a non-empty CSS selector up to 2048 characters; nothing was sent.",
                                "Pass a valid CSS selector for scope or selector, or omit it.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let Ok(diff_opt) = parse_bool_opt(args.get("diff")) else {
                return Err((
                    invalid_arg(
                        "diff must be a boolean; nothing was sent.",
                        "Pass diff: true or false.",
                    ),
                    false,
                ));
            };
            let want_diff =
                args.get("mode").and_then(Value::as_str) == Some("diff") || diff_opt == Some(true);
            let base_observation_id = args
                .get("baseObservationId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            // annotate: a fresh full viewport observation with its screenshot; the host
            // draws the numbered boxes on the redacted capture.
            match parse_bool_opt(args.get("annotate")) {
                Ok(None | Some(false)) => {}
                Ok(Some(true))
                    if wants_observe_screenshot
                        && !want_diff
                        && base_observation_id.is_none()
                        && full_page != Some(true) =>
                {
                    *annotate_marks = true;
                }
                _ => {
                    return Err((
                        invalid_arg(
                            "annotate takes true with screenshot: true on a fresh viewport observation (no diff, baseObservationId or fullPage); nothing was sent.",
                            "Call tab.annotatedScreenshot().",
                        ),
                        false,
                    ));
                }
            }
            let query = match args.get("query") {
                None => None,
                Some(Value::String(text)) => {
                    serde_json::from_value::<ScreenTabObserveQuery>(json!({ "text": text })).ok()
                }
                Some(v) => serde_json::from_value::<ScreenTabObserveQuery>(v.clone()).ok(),
            };
            if args.get("query").is_some() && (query.is_none() || want_diff) {
                return Err((
                    invalid_arg(
                        "observe query is a nonempty string or { text, role, name } of nonempty strings, on a fresh observation (no diff); nothing was sent.",
                        "Pass tab.observe({ query: \"Sign in\" }) or tab.observe({ query: { role: \"button\", name: \"Sign in\" } }).",
                    ),
                    false,
                ));
            }
            let Ok(delta_capable) = parse_bool_opt(args.get("deltaCapable")) else {
                return Err((
                    invalid_arg(
                        "deltaCapable must be a boolean; nothing was sent.",
                        "Omit deltaCapable or pass true/false.",
                    ),
                    false,
                ));
            };
            *observe_meta = Some(ObserveMeta {
                interactive_only: interactive_only.unwrap_or(false),
                // The backends read the whole page when fullPage is left out.
                full_page: full_page.unwrap_or(true),
                scope: scope.as_ref().map(|s| s.as_str().to_owned()),
                want_diff,
                base_observation_id,
                delta_capable: delta_capable.unwrap_or(false),
            });
            ScreenTabRequest::Observe {
                internal: None,
                tab_ref: tab_ref.clone(),
                limits: Some(limits),
                interactive_only,
                full_page,
                scope,
                query,
                compact,
            }
        }
        TabMethod::Logs => {
            let (since, since_timestamp_ms) = match args.get("since") {
                None => (None, None),
                Some(Value::Number(num)) => match num.as_u64().filter(|n| *n < (1u64 << 53)) {
                    Some(n) if n >= 1_000_000_000_000 => (None, Some(n)),
                    Some(n) => (Some(n), None),
                    None => {
                        return Err((
                            invalid_arg(
                                "since must be a non-negative integer or ISO 8601 timestamp; nothing was sent.",
                                "Pass the next sequence value or an ISO 8601 instant.",
                            ),
                            false,
                        ));
                    }
                },
                Some(Value::String(s)) => {
                    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) else {
                        return Err((
                            invalid_arg(
                                "since string must be a valid RFC 3339 / ISO 8601 timestamp; nothing was sent.",
                                "Pass an ISO 8601 instant such as \"2026-12-01T00:00:00Z\".",
                            ),
                            false,
                        ));
                    };
                    let ms = dt.timestamp_millis();
                    if ms < 0 || (ms as u64) >= (1u64 << 53) {
                        return Err((
                            invalid_arg(
                                "since timestamp must be a non-negative instant; nothing was sent.",
                                "Pass a valid ISO 8601 instant after 1970-01-01T00:00:00Z.",
                            ),
                            false,
                        ));
                    }
                    (None, Some(ms as u64))
                }
                Some(_) => {
                    return Err((
                        invalid_arg(
                            "since must be a non-negative integer or ISO 8601 timestamp; nothing was sent.",
                            "Pass the next sequence value or an ISO 8601 instant.",
                        ),
                        false,
                    ));
                }
            };
            ScreenTabRequest::Logs {
                tab_ref: tab_ref.clone(),
                since,
                since_timestamp_ms,
            }
        }
        TabMethod::Click | TabMethod::RightClick => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "click requires a valid element ref, selector, or point; nothing was sent.",
                            "Pass an observed element handle, CSS selector, or screenshot point.",
                        ),
                        false,
                    ));
                }
            };
            let button = if method == TabMethod::RightClick {
                Some(ScreenTabMouseButton::Right)
            } else {
                match args.get("button") {
                    None => None,
                    Some(v) => match v.as_str() {
                        Some("left") => Some(ScreenTabMouseButton::Left),
                        Some("right") => Some(ScreenTabMouseButton::Right),
                        _ => {
                            return Err((
                                invalid_arg(
                                    "button must be \"left\" or \"right\"; nothing was sent.",
                                    "Omit button or pass \"left\" or \"right\".",
                                ),
                                false,
                            ));
                        }
                    },
                }
            };
            let count = match args.get("count") {
                None => None,
                Some(v) => match v.as_u64().filter(|n| (1..=3).contains(n)) {
                    Some(n) => Some(n as u8),
                    None => {
                        return Err((
                            invalid_arg(
                                "count must be 1, 2, or 3; nothing was sent.",
                                "Pass count: 1, 2, or 3.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                return Err((
                    invalid_arg(
                        "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                        "Pass modifiers such as [\"cmd\"] or [\"shift\"].",
                    ),
                    false,
                ));
            };
            let Ok(checked) = parse_bool_opt(args.get("checked")) else {
                return Err((
                    invalid_arg(
                        "checked must be a boolean; nothing was sent.",
                        "Pass checked: true or false.",
                    ),
                    false,
                ));
            };
            let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                return Err((
                    invalid_arg(
                        "timeoutMs must be a non-negative integer; nothing was sent.",
                        "Pass timeoutMs in milliseconds.",
                    ),
                    false,
                ));
            };
            let alone = count.is_none_or(|count| count == 1) && checked.is_none();
            ScreenTabRequest::Click {
                tab_ref: tab_ref.clone(),
                target,
                button,
                count,
                modifiers,
                checked,
                timeout_ms,
                hold_ms: hold_ms(args, alone)?,
            }
        }
        TabMethod::Hover => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "hover requires a valid element ref, selector, or point; nothing was sent.",
                            "Pass an observed element handle, CSS selector, or screenshot point.",
                        ),
                        false,
                    ));
                }
            };
            let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                return Err((
                    invalid_arg(
                        "timeoutMs must be a non-negative integer; nothing was sent.",
                        "Pass timeoutMs in milliseconds.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::Hover {
                tab_ref: tab_ref.clone(),
                target,
                timeout_ms,
            }
        }
        TabMethod::TypeText => {
            let Some(text) = args
                .get("text")
                .and_then(Value::as_str)
                .and_then(ScreenRelayText::new)
            else {
                return Err((
                    invalid_arg(
                        "type_text requires valid text without disallowed control characters; nothing was sent.",
                        "Pass a text string up to 65536 characters.",
                    ),
                    false,
                ));
            };
            if let Err(err) = crate::secrets::refuse_vault_fill_marker(text.as_str()) {
                return Err((refused(err.code, &err.to_string(), err.guidance), false));
            }
            let replace = args.get("replace").map_or(Some(false), Value::as_bool);
            let (Ok(target), Some(replace)) = (parse_target(args), replace) else {
                return Err((
                    invalid_arg(
                        "Invalid target or replace for type_text; nothing was sent.",
                        "Pass an observed element handle, CSS selector, or omit target. replace is true or false.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::TypeText {
                tab_ref: tab_ref.clone(),
                text,
                target,
                replace: replace.then_some(true),
            }
        }
        TabMethod::Paste => {
            let text = args.get("text").and_then(Value::as_str);
            let html = args.get("html").map_or(Some(false), Value::as_bool);
            let (Some(text), Some(html), Ok(target)) = (
                text.and_then(ScreenRelayText::new),
                html,
                parse_target(args),
            ) else {
                return Err((
                    invalid_arg(
                        "tab_paste requires valid text; nothing was sent.",
                        "Pass a text string up to 65536 characters, html as true or false, and an observed element handle or CSS selector, or omit target.",
                    ),
                    false,
                ));
            };
            if let Err(err) = crate::secrets::refuse_vault_fill_marker(text.as_str()) {
                return Err((refused(err.code, &err.to_string(), err.guidance), false));
            }
            ScreenTabRequest::Paste(goat2_contracts::screen_relay::ScreenTabPaste {
                tab_ref: tab_ref.clone(),
                text,
                target,
                html: html.then_some(true),
            })
        }
        TabMethod::PressKey => {
            let Some(key) = args
                .get("key")
                .and_then(Value::as_str)
                .and_then(ScreenRelayKey::new)
            else {
                return Err((
                    invalid_arg(
                        "press_key requires a non-empty key name; nothing was sent.",
                        "Pass a key such as \"Enter\" or \"Tab\".",
                    ),
                    false,
                ));
            };
            let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                return Err((
                    invalid_arg(
                        "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                        "Pass valid modifiers.",
                    ),
                    false,
                ));
            };
            let Ok(target) = parse_target(args) else {
                return Err((
                    invalid_arg(
                        "Invalid target for press_key; nothing was sent.",
                        "Pass an observed element handle, CSS selector, point, or omit target.",
                    ),
                    false,
                ));
            };
            // The person could copy something while the engine clicks, after the clipboard was checked.
            let chord = args
                .as_object()
                .and_then(classify_tab_press_key_clipboard_chord);
            if target.is_some() && chord.is_some() {
                return Err((
                    invalid_arg(
                        "A copy, cut or paste key takes no target; nothing was sent.",
                        "Click the target, then press the key without one.",
                    ),
                    false,
                ));
            }
            ScreenTabRequest::PressKey {
                tab_ref: tab_ref.clone(),
                key,
                modifiers,
                target,
                hold_ms: hold_ms(args, chord.is_none())?,
            }
        }
        TabMethod::Scroll => {
            let Ok(target) = parse_target(args) else {
                return Err((
                    invalid_arg(
                        "Invalid target for scroll; nothing was sent.",
                        "Pass an observed element handle, CSS selector, point (or x/y), or omit target.",
                    ),
                    false,
                ));
            };
            let Ok(delta_x) = parse_scroll_delta(args, "deltaX", "scrollX") else {
                return Err((
                    invalid_arg(
                        "deltaX/scrollX must be a finite integer (and non-conflicting); nothing was sent.",
                        "Pass numeric scroll deltas.",
                    ),
                    false,
                ));
            };
            let Ok(delta_y) = parse_scroll_delta(args, "deltaY", "scrollY") else {
                return Err((
                    invalid_arg(
                        "deltaY/scrollY must be a finite integer (and non-conflicting); nothing was sent.",
                        "Pass numeric scroll deltas.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::Scroll {
                tab_ref: tab_ref.clone(),
                target,
                delta_x,
                delta_y,
            }
        }
        TabMethod::SetValue => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "set_value requires a valid element ref or selector; nothing was sent.",
                            "Pass an observed element handle or CSS selector.",
                        ),
                        false,
                    ));
                }
            };
            let Some(text) = args
                .get("text")
                .or_else(|| args.get("value"))
                .and_then(Value::as_str)
                .and_then(ScreenRelayText::new)
            else {
                return Err((
                    invalid_arg(
                        "set_value requires a valid text string; nothing was sent.",
                        "Pass a string value (empty string is allowed to clear a field).",
                    ),
                    false,
                ));
            };
            if let Err(err) = crate::secrets::refuse_vault_fill_marker(text.as_str()) {
                return Err((refused(err.code, &err.to_string(), err.guidance), false));
            }
            ScreenTabRequest::SetValue {
                tab_ref: tab_ref.clone(),
                target,
                text,
            }
        }
        TabMethod::Drag => {
            let Ok(path) = parse_drag_path(args.get("path")) else {
                return Err((
                    invalid_arg(
                        "drag path must be an array of 2 to 64 {x, y} points; nothing was sent.",
                        "Pass path: [{x, y}, ...] with 2 to 64 finite points.",
                    ),
                    false,
                ));
            };
            let Ok(steps) = parse_drag_steps(args.get("steps")) else {
                return Err((
                    invalid_arg(
                        "drag steps must be an integer from 1 to 64; nothing was sent.",
                        "Pass steps between 1 and 64, or omit it.",
                    ),
                    false,
                ));
            };
            let from = parse_drag_end(
                args,
                "sourceRef",
                "sourceSelector",
                "point",
                Some("sourcePoint"),
            )
            .or_else(|| {
                path.as_ref()
                    .and_then(|pts| pts.first().copied())
                    .map(|point| ScreenTabTarget::Point { point })
            });
            let Some(from) = from else {
                return Err((
                    invalid_arg(
                        "drag requires a valid source target or path; nothing was sent.",
                        "Pass source and destination elements/points, or a path array of {x, y} points.",
                    ),
                    false,
                ));
            };
            let to = parse_drag_end(
                args,
                "destinationRef",
                "destinationSelector",
                "toPoint",
                Some("destinationPoint"),
            )
            .or_else(|| {
                path.as_ref()
                    .and_then(|pts| pts.last().copied())
                    .map(|point| ScreenTabTarget::Point { point })
            });
            let Some(to) = to else {
                return Err((
                    invalid_arg(
                        "drag requires a valid destination target or path; nothing was sent.",
                        "Pass source and destination elements/points, or a path array of {x, y} points.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::Drag {
                tab_ref: tab_ref.clone(),
                from,
                to,
                steps: steps.and_then(ScreenTabDragSteps::new),
                path: path.and_then(ScreenTabDragPath::new),
            }
        }
        TabMethod::SelectText => {
            let target = match parse_target(args) {
                Ok(Some(t)) => t,
                _ => {
                    return Err((
                        invalid_arg(
                            "select_text requires a valid element ref or selector; nothing was sent.",
                            "Pass an observed element handle or CSS selector.",
                        ),
                        false,
                    ));
                }
            };
            let Some(text) = args
                .get("text")
                .and_then(Value::as_str)
                .and_then(ScreenRelayText::new)
            else {
                return Err((
                    invalid_arg(
                        "select_text requires a valid text string; nothing was sent.",
                        "Pass the text to select.",
                    ),
                    false,
                ));
            };
            let Ok(occurrence) = parse_u32_opt(args.get("occurrence")) else {
                return Err((
                    invalid_arg(
                        "occurrence must be a non-negative integer; nothing was sent.",
                        "Pass a non-negative integer occurrence.",
                    ),
                    false,
                ));
            };
            let prefix = match args.get("prefix") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                    Some(s) => Some(s),
                    None => {
                        return Err((
                            invalid_arg(
                                "Invalid prefix for select_text; nothing was sent.",
                                "Pass a valid string prefix.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let suffix = match args.get("suffix") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                    Some(s) => Some(s),
                    None => {
                        return Err((
                            invalid_arg(
                                "Invalid suffix for select_text; nothing was sent.",
                                "Pass a valid string suffix.",
                            ),
                            false,
                        ));
                    }
                },
            };
            let selection = match args.get("selection") {
                None => None,
                Some(v) => match v.as_str() {
                    Some("text") => Some(ScreenTabTextSelection::Text),
                    Some("cursor_before") => Some(ScreenTabTextSelection::CursorBefore),
                    Some("cursor_after") => Some(ScreenTabTextSelection::CursorAfter),
                    _ => {
                        return Err((
                            invalid_arg(
                                "selection must be \"text\", \"cursor_before\", or \"cursor_after\"; nothing was sent.",
                                "Pass a valid selection mode.",
                            ),
                            false,
                        ));
                    }
                },
            };
            ScreenTabRequest::SelectText {
                tab_ref: tab_ref.clone(),
                target,
                text,
                occurrence,
                prefix,
                suffix,
                selection,
            }
        }
        TabMethod::VerifyState => {
            let condition = match parse_condition(args) {
                Ok(condition) => condition,
                Err(ConditionParseError::Unsupported(message, next_step)) => {
                    return Err((refused("unsupported", message, next_step), false));
                }
                Err(ConditionParseError::LoadState) => {
                    return Err((
                        invalid_arg(
                            "verify_state has an unknown load state; nothing was sent.",
                            LOAD_STATE_STEP,
                        ),
                        false,
                    ));
                }
                Err(ConditionParseError::Invalid) => {
                    return Err((
                        invalid_arg(
                            "Invalid verify_state condition; nothing was sent.",
                            "Pass valid condition fields such as text, url, loadState, or target.",
                        ),
                        false,
                    ));
                }
            };
            ScreenTabRequest::VerifyState {
                tab_ref: tab_ref.clone(),
                condition: Box::new(condition),
            }
        }
        TabMethod::WaitFor if is_download_wait(args) => {
            match download_wait_request(args, tab_ref) {
                Ok(request) => request,
                Err(refusal) => return Err((refusal, false)),
            }
        }
        TabMethod::WaitFor => {
            let condition = match parse_condition(args) {
                Ok(condition) => condition,
                Err(ConditionParseError::Unsupported(message, next_step)) => {
                    return Err((refused("unsupported", message, next_step), false));
                }
                Err(ConditionParseError::LoadState) => {
                    return Err((
                        invalid_arg(
                            "wait_for has an unknown load state; nothing was sent.",
                            LOAD_STATE_STEP,
                        ),
                        false,
                    ));
                }
                Err(ConditionParseError::Invalid) => {
                    return Err((
                        invalid_arg(
                            "Invalid wait_for condition; nothing was sent.",
                            "Pass valid condition fields such as text, url, loadState, or target.",
                        ),
                        false,
                    ));
                }
            };
            let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                return Err((
                    invalid_arg(
                        "timeoutMs must be a non-negative integer; nothing was sent.",
                        "Pass timeoutMs in milliseconds.",
                    ),
                    false,
                ));
            };
            ScreenTabRequest::WaitFor {
                tab_ref: tab_ref.clone(),
                condition: Box::new(condition),
                timeout_ms: Some(timeout_ms.unwrap_or(15_000)),
            }
        }
        _ => unreachable!("call_impl routes only these tab methods here"),
    })
}

#[cfg(test)]
#[test]
fn fill_marker_tests_reject_type_paste_and_set_value() {
    let ctx = tests::direct_ctx(64 * 1024);
    let tid = goat2_contracts::ThreadId::new("goat2-local:thr-1");
    let tab_id = ScreenRelayTabId::new("t1").unwrap();
    let tab = ScreenTabRef {
        thread_id: tid,
        tab_id,
        generation: 1,
    };
    let (no_url, bad) = (|| None, || json!({}));
    let cases = [
        (TabMethod::TypeText, json!({"text": "[filled from vault]"})),
        (TabMethod::Paste, json!({"text": "x [filled from login] y"})),
        (
            TabMethod::SetValue,
            json!({"selector": "#p", "text": "[FILLED FROM ..]"}),
        ),
    ];
    for (m, a) in cases {
        let (mut ann, mut obs) = (false, None);
        let r = input_request(m, &a, &ctx, &tab, &no_url, &bad, false, &mut ann, &mut obs);
        let (err, started) = r.unwrap_err();
        assert!(!started && err["error"]["code"] == "fill_marker_refused");
        assert!(
            err["error"]["nextStep"]
                .as_str()
                .unwrap_or("")
                .contains("fillSecret")
        );
    }
}
