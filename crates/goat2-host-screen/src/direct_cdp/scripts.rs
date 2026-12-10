//! Isolated-world DOM functions and action witnesses.
use goat2_contracts::screen_relay::ScreenTabCondition;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const OBSERVE_FN: &str = include_str!("js/observe.js");
pub(crate) const QUERY_SELECTOR_FN: &str = include_str!("js/query_selector.js");
pub(crate) const CENTER_BY_ID_FN: &str = include_str!("js/center_by_id.js");
pub(crate) const CENTER_BY_SELECTOR_FN: &str = include_str!("js/center_by_selector.js");
pub(crate) const FOCUS_EDITABLE_BY_ID_FN: &str = include_str!("js/focus_editable_by_id.js");
pub(crate) const SELECT_OPTION_BY_ID_FN: &str = include_str!("js/select_option_by_id.js");
pub(crate) const SELECT_TEXT_BY_ID_FN: &str = include_str!("js/select_text_by_id.js");
pub(crate) const CHECK_FILE_INPUT_BY_ID_FN: &str = include_str!("js/check_file_input_by_id.js");
pub(crate) const GET_ELEMENT_BY_ID_FN: &str = include_str!("js/get_element_by_id.js");
pub(crate) const SET_VALUE_BY_ID_FN: &str = include_str!("js/set_value_by_id.js");
pub(crate) const SCROLL_FN: &str = include_str!("js/scroll.js");
pub(crate) const COLLECT_REDACTION_FN: &str = include_str!("js/collect_redaction.js");
pub(crate) const PAGE_WAIT_FN: &str = include_str!("js/page_wait.js");
pub(crate) const PAGE_WITNESS_FN: &str = include_str!("js/page_witness.js");
pub(crate) const WITNESS_QUIET_MS: u64 = 200;
pub(crate) const MAX_PAGE_WAIT_MS: u64 = 120_000;
pub(crate) const ACTION_SETTLE_MS: u64 = 50;
pub(crate) const DEFAULT_WAIT_FOR_MS: u64 = 5_000;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageWaitArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    pub timeout_ms: u64,
}
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageWitnessArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_mut_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_event_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_active_element: Option<bool>,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageWaitResult {
    pub met: bool,
    pub elapsed_ms: u64,
    pub selector_matched: Option<bool>,
    pub reason: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageActionWitness {
    pub doc_id: String,
    pub mut_seq: u64,
    pub event_seq: u64,
    pub quiet_ms: u64,
    pub active_element: Option<Value>,
}

pub(crate) fn page_wait_call(args: &PageWaitArgs) -> (&'static str, Value) {
    (PAGE_WAIT_FN, json!([{ "value": args }]))
}
pub(crate) fn page_witness_call(args: &PageWitnessArgs) -> (&'static str, Value) {
    (PAGE_WITNESS_FN, json!([{ "value": args }]))
}
pub(crate) fn wait_args_from_condition(condition: &ScreenTabCondition) -> Option<PageWaitArgs> {
    let v = serde_json::to_value(condition).ok()?;
    let target = v.get("target");
    let selector = if let Some(t) = target {
        if t.get("kind")?.as_str()? != "selector" {
            return None;
        }
        let s = t.get("selector")?.as_str()?;
        if s.trim_start().starts_with("role=") {
            return None;
        }
        Some(s.to_owned())
    } else {
        None
    };
    let text = v.get("text").and_then(Value::as_str).map(str::to_owned);
    if selector.is_none() && text.is_none() {
        return None;
    }
    let has_target = selector.is_some();
    Some(PageWaitArgs {
        selector,
        text,
        state: has_target
            .then(|| v.get("state").and_then(Value::as_str).map(str::to_owned))
            .flatten(),
        enabled: has_target
            .then(|| v.get("enabled").and_then(Value::as_bool))
            .flatten(),
        checked: has_target
            .then(|| v.get("checked").and_then(Value::as_bool))
            .flatten(),
        selected: has_target
            .then(|| v.get("selected").and_then(Value::as_bool))
            .flatten(),
        timeout_ms: 0,
    })
}
pub(crate) fn parse_page_wait_result(v: &Value) -> Option<PageWaitResult> {
    let met = v.get("met")?.as_bool()?;
    let elapsed_ms = v.get("elapsedMs")?.as_f64()?.max(0.0).round() as u64;
    let reason = v
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| {
            [
                "invalid_selector",
                "selector_not_found",
                "not_visible",
                "still_visible",
                "still_attached",
                "state_mismatch",
                "text_not_found",
            ]
            .contains(s)
        })
        .map(str::to_owned);
    Some(PageWaitResult {
        met,
        elapsed_ms,
        selector_matched: v.get("selectorMatched").and_then(Value::as_bool),
        reason,
    })
}
pub(crate) fn parse_page_action_witness(v: &Value) -> Option<PageActionWitness> {
    let mut w: PageActionWitness = serde_json::from_value(v.clone()).ok()?;
    w.active_element = v.get("activeElement").cloned();
    if let Some(Value::Object(ref mut active)) = w.active_element {
        active.retain(|key, value| match key.as_str() {
            "tagName" => value.as_str().is_some_and(|s| s.len() <= 64),
            "focusId" | "selectionStart" | "selectionEnd" => {
                value.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
            }
            "filled" | "checked" | "expanded" | "focusFilled" => value.is_boolean(),
            "valueHash" | "textHash" | "focusValueHash" => value.as_str().is_some_and(|s| {
                s.len() == 16
                    && s.bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            }),
            _ => false,
        });
    } else if w
        .active_element
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        w.active_element = None;
    }
    if w.doc_id.is_empty()
        || w.doc_id.len() > 64
        || [w.mut_seq, w.event_seq, w.quiet_ms]
            .iter()
            .any(|n| *n > 9_007_199_254_740_991)
    {
        return None;
    }
    Some(w)
}
pub(crate) fn witness_mutation_evidence(
    op: &str,
    before: &PageActionWitness,
    after: &PageActionWitness,
) -> Vec<String> {
    if op == "type_text" {
        return vec![];
    }
    if before.doc_id != after.doc_id {
        return vec!["observed:navigation".into()];
    }
    let mut out = vec![];
    if op != "hover" && after.event_seq > before.event_seq {
        out.push("observed:input_event".into());
    }
    if after.mut_seq > before.mut_seq && before.quiet_ms >= WITNESS_QUIET_MS {
        out.push("observed:dom_mutated".into());
    }
    out
}
pub(crate) fn witness_active_evidence(
    op: &str,
    before: &PageActionWitness,
    after: &PageActionWitness,
) -> Vec<String> {
    if before.doc_id != after.doc_id {
        return vec![];
    }
    let (Some(a), Some(b)) = (&before.active_element, &after.active_element) else {
        return vec![];
    };
    if b.is_null() {
        return vec![];
    }
    let typing = op == "type_text";
    let moved = a.is_null()
        || (a.get("focusId").is_some()
            && b.get("focusId").is_some()
            && a.get("focusId") != b.get("focusId"));
    let changed = |x: &Value, k: &str, y: &Value, l: &str| {
        x.get(k).is_some() && y.get(l).is_some() && x.get(k) != y.get(l)
    };
    let mut out = vec![];
    if moved && !typing {
        out.push("observed:focus_changed".into());
    }
    if moved
        && typing
        && (changed(b, "focusFilled", b, "filled") || changed(b, "focusValueHash", b, "valueHash"))
    {
        out.push("observed:value_changed".into());
    }
    if !moved && !a.is_null() {
        if !typing
            && (a.get("checked") != b.get("checked") || a.get("expanded") != b.get("expanded"))
        {
            out.push("observed:state_changed".into());
        }
        if changed(a, "filled", b, "filled")
            || changed(a, "valueHash", b, "valueHash")
            || (op == "press_key"
                && (a.get("selectionStart") != b.get("selectionStart")
                    || a.get("selectionEnd") != b.get("selectionEnd")))
        {
            out.push("observed:value_changed".into());
        }
        if !typing && changed(a, "textHash", b, "textHash") {
            out.push("observed:dom_changed".into());
        }
    }
    out
}
#[cfg(test)]
#[path = "scripts_tests.rs"]
mod tests;

/// True for selectors that can probe substrings of attributes or field values.
pub(crate) fn wait_selector_reads_attribute_text(selector: &str) -> bool {
    let mut decoded = String::new();
    let mut chars = selector.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            decoded.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            if let Some(next) = chars.next() {
                hex.push(next);
            }
        }
        if !hex.is_empty() {
            if chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                chars.next();
            }
            let ch = u32::from_str_radix(&hex, 16)
                .ok()
                .and_then(char::from_u32)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}');
            decoded.push(ch);
        } else if let Some(next) = chars.next() {
            decoded.push(next);
        }
    }
    let lower = decoded.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for (i, &c) in bytes.iter().enumerate() {
        if b"~|^$*".contains(&c)
            && bytes[i + 1..]
                .iter()
                .copied()
                .find(|c| !c.is_ascii_whitespace())
                == Some(b'=')
        {
            return true;
        }
        if c == b'[' {
            let mut name = lower[i + 1..].trim_start();
            if let Some(end) = name.find('|')
                && !name[..end].contains([']', '='])
            {
                name = name[end + 1..].trim_start();
            }
            if let Some(rest) = name.strip_prefix("value")
                && rest.starts_with(|c: char| c.is_ascii_whitespace() || "] = ~|^$*".contains(c))
            {
                return true;
            }
        }
    }
    false
}

/// Attach confirmed evidence only to successful outcomes, keeping the first occurrence of each item.
pub(crate) fn attach_evidence(outcome: &mut Value, evidence: &[String]) {
    if evidence.is_empty() || outcome.get("kind").and_then(Value::as_str) != Some("ok") {
        return;
    }
    let Some(object) = outcome.as_object_mut() else {
        return;
    };
    let value = object.entry("value").or_insert_with(|| json!({}));
    if !value.is_object() {
        *value = json!({});
    }
    let Some(base) = value.as_object_mut() else {
        return;
    };
    let mut unique = Vec::new();
    for item in evidence {
        if !unique.contains(item) {
            unique.push(item.clone());
        }
    }
    base.insert(
        "_verification".into(),
        json!({"verdict":"confirmed","evidence":unique}),
    );
}
