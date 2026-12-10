use super::*;

pub(super) fn focus_restoration_warning(value: Option<&Value>) -> Option<String> {
    let focus = object(value)?;
    let pid = safe_integer(focus.get("prior_pid"))
        .filter(|p| *p > 0.0)
        .map(js_integer);
    let reason =
        string(focus.get("reason")).map(|r| utf16_prefix(&collapse_js_space(r), 100).to_owned());
    let of_pid = |prefix: &str| {
        pid.as_ref()
            .map(|p| format!("{prefix}{p})"))
            .unwrap_or_default()
    };
    match focus.get("status").and_then(Value::as_str) {
        Some("abandoned") => Some(match reason.as_deref() {
            Some("panic") => format!(
                "focus restoration failed (panic): the prior app{} may not have been restored",
                of_pid(" (pid ")
            ),
            Some("unconfirmed") => format!(
                "focus restoration unconfirmed: the prior app{} may not be in front",
                of_pid(" (pid ")
            ),
            _ => format!(
                "focus restoration abandoned{}{}",
                reason
                    .as_deref()
                    .filter(|r| !r.is_empty())
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default(),
                of_pid(" (prior app pid ")
            ),
        }),
        Some("restored") => Some(format!(
            "focus restored to the prior app{}",
            of_pid(" (pid ")
        )),
        _ => None,
    }
}

/// text.split(/(?<=[.!?])\s+/u): split at each run of JavaScript whitespace that follows ., ! or ?.
pub(super) fn split_sentences(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if is_js_space(c) && matches!(previous, Some('.' | '!' | '?')) {
            parts.push(&text[start..at]);
            let mut end = at + c.len_utf8();
            while let Some(&(next_at, next)) = chars.peek() {
                if !is_js_space(next) {
                    break;
                }
                end = next_at + next.len_utf8();
                chars.next();
            }
            start = end;
            previous = None;
            continue;
        }
        previous = Some(c);
    }
    parts.push(&text[start..]);
    parts
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningSource {
    Input,
    Read,
}

/// Driver notes the model must see; only an input's own text can carry a disabled-action note.
pub fn driver_warnings(reply: &Value, source: WarningSource) -> Vec<String> {
    let fields = object(driver_value(reply));
    let texts = texts(object(reply.get("result")));
    let mut focus = get(fields, "focus_restoration").cloned();
    if !fields.is_some_and(|f| f.contains_key("focus_restoration")) {
        const PREFIX: &str = "focus_restoration: ";
        for text in texts.iter().flatten() {
            let Some(rest) = text.strip_prefix(PREFIX) else {
                continue;
            };
            if let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(rest) {
                focus = Some(parsed);
                break;
            }
        }
    }
    let focus_warning = focus_restoration_warning(focus.as_ref());
    let is_string = |key: &str| get(fields, key).is_some_and(Value::is_string);
    let input_texts: &[Option<&str>] =
        if source == WarningSource::Input && !is_string("warning") && !is_string("note") {
            &texts
        } else {
            &[]
        };
    const UNVERIFIED: &str = "Its effect is unverified.";
    let marked = input_texts
        .iter()
        .flatten()
        .find(|t| t.contains(UNVERIFIED));
    // marked.split(UNVERIFIED, 2)[1]: the text between the first and any second mark.
    let after = marked.and_then(|m| {
        let (_, rest) = m.split_once(UNVERIFIED)?;
        Some(rest.find(UNVERIFIED).map_or(rest, |end| &rest[..end]))
    });
    let fallback = if get(fields, "effect").and_then(Value::as_str) == Some("suspected_noop") {
        input_texts
            .iter()
            .flatten()
            .find(|t| t.contains("disabled"))
            .copied()
    } else {
        None
    };
    let disabled = after
        .or(fallback)
        .and_then(|text| {
            split_sentences(text)
                .into_iter()
                .find(|s| s.to_ascii_lowercase().contains("disabled"))
        })
        .map(str::to_owned);
    let focus_unconfirmed = (source == WarningSource::Input
        && get(fields, "focus_confirmed") == Some(&Value::Bool(false)))
    .then(|| "target focus was not confirmed after input; verify focus before typing".to_owned());
    let not_editable = refusal_code(fields) == Some("not_editable");
    let keys_not_sent = get(fields, "keys_sent") == Some(&Value::Bool(false));
    let not_sent_warning = if source == WarningSource::Input && not_editable && keys_not_sent {
        Some("target focus was not confirmed; no text or keys were sent".to_owned())
    } else if source == WarningSource::Input && keys_not_sent {
        Some("no text or keys were sent".to_owned())
    } else if source == WarningSource::Input && not_editable {
        Some("target element is not editable".to_owned())
    } else {
        None
    };
    let mut warnings: Vec<String> = Vec::new();
    for item in [
        focus_warning,
        focus_unconfirmed,
        not_sent_warning,
        disabled,
        string(get(fields, "note")).map(str::to_owned),
        string(get(fields, "warning")).map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    {
        let item = utf16_prefix(js_trim(&collapse_js_space(&item)), 200).to_owned();
        if !item.is_empty() && !warnings.contains(&item) {
            warnings.push(item);
        }
    }
    warnings.truncate(4);
    warnings
}

/// v1 ScreenHostDispatchResult's receipt category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchCategory {
    Confirmed,
    Partial,
    Refused,
    SuspectedNoop,
    Unverifiable,
}

/// v1 ScreenHostDispatchResult as driverResult fills it.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchResult {
    pub value: Option<Value>,
    pub category: DispatchCategory,
    pub warnings: Vec<String>,
    pub evidence: Vec<String>,
    pub safety: ActionOutcomeSafety,
    pub recovery_action: Option<RecoveryAction>,
}

/// An input tool's answer as a receipt category, read the way computer use reads it.
pub fn driver_result(tool: &str, reply: &Value) -> DispatchResult {
    let value = driver_value(reply);
    let fields = object(value);
    let effect = get(fields, "effect").and_then(Value::as_str);
    let focus_unconfirmed = get(fields, "focus_confirmed") == Some(&Value::Bool(false));
    let unreadable = readback_unreadable(fields);
    let not_editable = refusal_code(fields) == Some("not_editable");
    let keys_not_sent = get(fields, "keys_sent") == Some(&Value::Bool(false));
    // A typed or set value is confirmed only when the driver read it back (action_outcome.rs).
    let readback_missing = effect == Some("confirmed")
        && is_value_write_tool(Some(tool))
        && !value.is_some_and(value_write_proven);
    let category = match effect {
        Some("confirmed")
            if !focus_unconfirmed
                && !unreadable
                && !not_editable
                && !keys_not_sent
                && !readback_missing =>
        {
            DispatchCategory::Confirmed
        }
        Some("partial") => DispatchCategory::Partial,
        Some("refused") => DispatchCategory::Refused,
        Some("suspected_noop" | "no_drop" | "not_applied") => DispatchCategory::SuspectedNoop,
        _ if not_editable || keys_not_sent => DispatchCategory::SuspectedNoop,
        _ => DispatchCategory::Unverifiable,
    };
    let warnings = driver_warnings(reply, WarningSource::Input);
    let mut evidence = if category == DispatchCategory::Confirmed {
        vec!["driver:effect=confirmed".to_owned()]
    } else if category == DispatchCategory::Unverifiable
        && refusal_code(fields).is_none()
        && !keys_not_sent
    {
        Vec::new()
    } else {
        driver_evidence(fields)
    };
    if focus_unconfirmed {
        evidence.push("driver:focus_confirmed=false".to_owned());
    }
    if unreadable {
        evidence.push("driver:readback_available=false".to_owned());
    }
    if readback_missing {
        evidence.push("driver:value_readback=missing".to_owned());
    }
    let safety = driver_outcome_safety(Some(tool), reply, None);
    let recovery_action = match category {
        DispatchCategory::Confirmed => None,
        DispatchCategory::Partial
        | DispatchCategory::Unverifiable
        | DispatchCategory::SuspectedNoop => Some(clamp_recovery_action(
            effect,
            true,
            raw_recovery_action(fields),
            refusal_code(fields),
        )),
        DispatchCategory::Refused => Some(clamp_recovery_action(
            Some("refused"),
            safety.possible_commit,
            raw_recovery_action(fields),
            refusal_code(fields),
        )),
    };
    DispatchResult {
        value: value.cloned(),
        category,
        warnings,
        evidence,
        safety,
        recovery_action,
    }
}
