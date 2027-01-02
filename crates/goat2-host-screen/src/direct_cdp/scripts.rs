//! Isolated-world DOM functions and action witnesses.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The walk with its field and naming helpers in one scope around it.
pub(crate) const OBSERVE_FN: &str = concat!(
    "(function (opts, node) {\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_fields.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_names.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_read.js"),
    "return (\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/observe.js"),
    "\n)(opts, node);\n})"
);
/// The replace steps, with the walk's own judgement of what a secret field is around them.
pub(crate) const REPLACE_FIELD_FN: &str = concat!(
    "(function (opts, node) {\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_fields.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_names.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/secret_field.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/field_target.js"),
    "return (\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/replace_field.js"),
    "\n)(opts, node);\n})"
);
pub(crate) const PASTE_VIRTUAL_FN: &str = concat!(
    "(function (opts, node) {\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_fields.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/observe_names.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/secret_field.js"),
    include_str!("../../../../packages/browser-core/src/page-scripts/parts/field_target.js"),
    "return (\n",
    include_str!("../../../../packages/browser-core/src/page-scripts/paste_virtual.js"),
    "\n)(opts, node);\n})"
);
pub(crate) const QUERY_SELECTOR_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/query_selector.js");
pub(crate) const CENTER_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/center_by_id.js");
/// Waits until an input's target is slow enough to hit, and tells whether the page changed its words meanwhile.
pub(crate) const SETTLE_TARGET_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/settle_target.js");
pub(crate) const CHALLENGE_PROBE_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/challenge_probe.js");
pub(crate) const SELECT_OPTION_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/select_option_by_id.js");
pub(crate) const SELECT_TEXT_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/select_text_by_id.js");
pub(crate) const SET_VALUE_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/set_value_by_id.js");
pub(crate) const COLLECT_REDACTION_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/collect_redaction.js");
pub(crate) const MATCH_VALUE_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/match_value_by_id.js");
pub(crate) const PAGE_WAIT_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/page_wait.js");
pub(crate) const DOM_SETTLE_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/dom_settle.js");
pub(crate) const PAGE_WITNESS_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/page_witness.js");
pub(crate) const CLEAR_SESSION_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/clear_session_storage.js");
pub(crate) const FILL_FIELDS_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/fill_fields.js");
pub(crate) const FILLED_INPUT_WATCHER_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/filled_input_watcher.js");
pub(crate) const HISTORY_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/sensitive_history.js");
pub(crate) const HISTORY_READ_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/sensitive_history_read.js");
pub(crate) const PRINT_TEXT_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/print_text.js");
pub(crate) const SITE_PROBE_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/site_probe.js");
pub(crate) const TAB_FETCH_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/tab_fetch.js");
/// Checks the target is an enabled file input that takes this many files and answers the element.
pub(crate) const FILE_INPUT_BY_ID_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/file_input_by_id.js");
/// Every DOM-wide sensitive value (dynamicSecrets.ts DOM_COLLECT_SENSITIVE_VALUES_SCRIPT): password,
/// one-time-code and card fields and secret-labelled inputs, wherever they are on the page (offscreen,
/// hidden by layout, in open shadow roots), so redaction never depends on what is in view.
pub(crate) const SENSITIVE_VALUES_FN: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/sensitive_values.js");
pub(crate) const WITNESS_QUIET_MS: u64 = 200;
pub(crate) const MAX_PAGE_WAIT_MS: u64 = 120_000;
pub(crate) const ACTION_SETTLE_MS: u64 = 50;
pub(crate) const DEFAULT_WAIT_FOR_MS: u64 = 5_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageWaitClip {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageWaitFrameRule {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_same_origin_frames: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admitted_origins: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admitted_frames: Option<Vec<PageWaitFrameRule>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<PageWaitClip>,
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
                "text_offscreen",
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

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RedactionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RedactionField {
    pub index: usize,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub autocomplete: Option<String>,
    pub name: Option<String>,
    pub id: Option<String>,
    pub aria_label: Option<String>,
    pub placeholder: Option<String>,
    pub title: Option<String>,
    pub label_texts: Vec<String>,
    pub value: String,
    pub masked_by_css: bool,
    pub rects: Vec<RedactionRect>,
}
#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct RedactionText {
    pub index: usize,
    pub text: String,
    #[serde(default, rename = "maskedByCss")]
    pub masked_by_css: bool,
    pub rects: Vec<RedactionRect>,
}
#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct RedactionOpaque {
    pub reason: String,
    pub rect: RedactionRect,
}
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RedactionCollection {
    /// The origin of the document these boxes are from, read together with them.
    #[serde(default)]
    pub origin: String,
    pub dpr: f64,
    #[serde(default)]
    pub page_scale: Option<f64>,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub doc_width: f64,
    pub doc_height: f64,
    pub fields: Vec<RedactionField>,
    pub texts: Vec<RedactionText>,
    pub opaque: Vec<RedactionOpaque>,
    pub overflow: bool,
}
pub(crate) fn parse_redaction_collection(v: &Value) -> Option<RedactionCollection> {
    if !v.get("ok")?.as_bool()? {
        return None;
    }
    for f in v.get("fields")?.as_array()? {
        for key in [
            "type",
            "autocomplete",
            "name",
            "id",
            "ariaLabel",
            "placeholder",
            "title",
        ] {
            f.get(key)?;
        }
    }
    let c: RedactionCollection = serde_json::from_value(v.clone()).ok()?;
    let nums = [
        c.dpr,
        c.viewport_width,
        c.viewport_height,
        c.scroll_x,
        c.scroll_y,
        c.doc_width,
        c.doc_height,
    ];
    if nums.iter().any(|n| !n.is_finite())
        || c.dpr <= 0.0
        || c.viewport_width <= 0.0
        || c.viewport_height <= 0.0
        || c.doc_width <= 0.0
        || c.doc_height <= 0.0
    {
        return None;
    }
    let valid = |r: &RedactionRect| {
        [r.x, r.y, r.width, r.height].iter().all(|n| n.is_finite())
            && r.width > 0.0
            && r.height > 0.0
    };
    if c.fields
        .iter()
        .any(|f| f.rects.is_empty() || !f.rects.iter().all(valid))
        || c.texts
            .iter()
            .any(|t| t.rects.is_empty() || !t.rects.iter().all(valid))
        || c.opaque
            .iter()
            .any(|o| o.reason.is_empty() || !valid(&o.rect))
    {
        return None;
    }
    let mut field_indices = std::collections::HashSet::new();
    let mut text_indices = std::collections::HashSet::new();
    if c.fields.iter().any(|f| !field_indices.insert(f.index))
        || c.texts.iter().any(|t| !text_indices.insert(t.index))
    {
        return None;
    }
    Some(c)
}
pub(crate) fn same_layout(a: &RedactionCollection, b: &RedactionCollection) -> bool {
    let rect = |a: &RedactionRect, b: &RedactionRect| {
        (a.x - b.x).abs() <= 1.0
            && (a.y - b.y).abs() <= 1.0
            && (a.width - b.width).abs() <= 1.0
            && (a.height - b.height).abs() <= 1.0
    };
    let rects = |a: &[RedactionRect], b: &[RedactionRect]| {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| rect(a, b))
    };
    a.origin == b.origin
        && a.dpr == b.dpr
        && a.page_scale == b.page_scale
        && a.viewport_width == b.viewport_width
        && a.viewport_height == b.viewport_height
        && a.scroll_x == b.scroll_x
        && a.scroll_y == b.scroll_y
        && a.doc_width == b.doc_width
        && a.doc_height == b.doc_height
        && a.overflow == b.overflow
        && a.fields.len() == b.fields.len()
        && a.fields
            .iter()
            .zip(&b.fields)
            .all(|(a, b)| a.index == b.index && rects(&a.rects, &b.rects))
        && a.texts.len() == b.texts.len()
        && a.texts
            .iter()
            .zip(&b.texts)
            .all(|(a, b)| a.index == b.index && rects(&a.rects, &b.rects))
        && a.opaque.len() == b.opaque.len()
        && a.opaque
            .iter()
            .zip(&b.opaque)
            .all(|(a, b)| a.reason == b.reason && rect(&a.rect, &b.rect))
}
pub(crate) fn to_collected_frame(
    c: &RedactionCollection,
) -> crate::direct_cdp::redact::CollectedFrame {
    use crate::direct_cdp::redact::{CollectedField, CollectedFrame, CollectedText};
    CollectedFrame {
        fields: c
            .fields
            .iter()
            .map(|f| CollectedField {
                index: f.index,
                type_: f.type_.clone(),
                autocomplete: f.autocomplete.clone(),
                name: f.name.clone(),
                id: f.id.clone(),
                aria_label: f.aria_label.clone(),
                placeholder: f.placeholder.clone(),
                title: f.title.clone(),
                label_texts: f.label_texts.clone(),
                value: f.value.clone(),
                masked_by_css: f.masked_by_css,
            })
            .collect(),
        texts: c
            .texts
            .iter()
            .map(|t| CollectedText {
                index: t.index,
                text: t.text.clone(),
                at: t.rects.first().map(|r| (r.x, r.y, r.height)),
                masked_by_css: t.masked_by_css,
            })
            .collect(),
        overflow: c.overflow,
    }
}
