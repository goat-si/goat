//! Redaction for observed page data and screenshot decisions.
use goat2_host_secrets::redact::{self, FieldAttributes};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub(crate) struct FieldDescriptor {
    pub type_: Option<String>,
    pub autocomplete: Option<String>,
    pub name: Option<String>,
    pub id: Option<String>,
    pub aria_label: Option<String>,
    pub placeholder: Option<String>,
    pub title: Option<String>,
    pub label_texts: Vec<String>,
    pub value: Option<String>,
    pub masked_by_css: bool,
}

pub(crate) fn contains_luhn_card_number(s: &str) -> bool {
    let bytes = s.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit()
            || (start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'-'))
        {
            continue;
        }
        let mut digits = Vec::new();
        for &b in &bytes[start..] {
            if b.is_ascii_digit() {
                digits.push(b - b'0');
            } else if b != b' ' && b != b'-' {
                break;
            }
            if digits.len() > 19 {
                break;
            }
            if (13..=19).contains(&digits.len()) {
                let sum: u32 = digits
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(i, d)| {
                        let n = u32::from(*d) * if i % 2 == 1 { 2 } else { 1 };
                        if n > 9 { n - 9 } else { n }
                    })
                    .sum();
                if sum.is_multiple_of(10) && matches!(digits[0], 2..=6 | 9) {
                    return true;
                }
            }
        }
    }
    false
}
pub(crate) fn is_sensitive_field(d: &FieldDescriptor) -> bool {
    let t = d.type_.as_deref().unwrap_or("").to_ascii_lowercase();
    if [
        "checkbox", "radio", "button", "submit", "reset", "image", "range", "color", "file",
    ]
    .contains(&t.as_str())
    {
        return false;
    }
    let shared = FieldAttributes {
        r#type: d.type_.clone(),
        autocomplete: d.autocomplete.clone(),
        name: d.name.clone(),
        id: d.id.clone(),
    };
    if d.masked_by_css || redact::is_sensitive_field(&shared) {
        return true;
    }
    let hints = [
        d.autocomplete.as_ref(),
        d.name.as_ref(),
        d.id.as_ref(),
        d.aria_label.as_ref(),
        d.placeholder.as_ref(),
        d.title.as_ref(),
    ]
    .into_iter()
    .flatten()
    .chain(d.label_texts.iter());
    hints.into_iter().any(|s| {
        let s = s.to_lowercase();
        redact::is_secret_name(&s)
            || [
                "one-time-code",
                "cc-number",
                "cc-csc",
                "cc-exp",
                "cc-name",
                "verification",
                "security code",
                "card",
                "cvv",
                "cvc",
                "계좌",
                "주민",
                "인증",
                "비밀",
                "암호",
                "카드",
                "생년",
            ]
            .iter()
            .any(|h| s.contains(h))
    }) || d.value.as_deref().is_some_and(contains_luhn_card_number)
}
pub(crate) fn redact_url(raw: &str) -> String {
    if raw.to_ascii_lowercase().starts_with("data:") {
        return "data:,…".into();
    }
    let Ok(mut u) = url::Url::parse(raw) else {
        return if raw.contains("://") {
            "[REDACTED]".into()
        } else {
            redact::redact_text(raw)
        };
    };
    let _ = u.set_username("");
    let _ = u.set_password(None);
    let pairs: Vec<(String, String)> = u
        .query_pairs()
        .map(|(k, v)| {
            let key = k.to_lowercase();
            let secret = redact::is_secret_name(&key)
                || [
                    "token",
                    "key",
                    "code",
                    "auth",
                    "sig",
                    "signature",
                    "session",
                    "jwt",
                    "credential",
                    "x-amz-credential",
                ]
                .contains(&key.as_str());
            (
                k.into_owned(),
                if secret {
                    "[REDACTED]".into()
                } else {
                    v.into_owned()
                },
            )
        })
        .collect();
    if u.query().is_some() {
        u.set_query(None);
        u.query_pairs_mut().extend_pairs(pairs);
    }
    if u.fragment().is_some_and(redact::is_secret_name) {
        u.set_fragment(None);
    }
    redact::redact_text(u.as_str())
}
pub(crate) fn redact_observed_text(raw: &str) -> String {
    if contains_luhn_card_number(raw) {
        return "[REDACTED]".into();
    }
    let mut out = String::new();
    for part in raw.split_inclusive(char::is_whitespace) {
        if part.contains("://") || part.to_ascii_lowercase().starts_with("data:") {
            out.push_str(&redact_url(part.trim_end()));
            out.push_str(&part[part.trim_end().len()..]);
        } else {
            out.push_str(part);
        }
    }
    redact::redact_text(&out)
}
pub(crate) fn redact_unknown_value(value: &mut Value) {
    fn walk(v: &mut Value, depth: usize) {
        if depth > 16 {
            *v = json!("[max-depth]");
            return;
        }
        match v {
            Value::String(s) => *s = redact_observed_text(s),
            Value::Array(a) => {
                for v in a {
                    walk(v, depth + 1);
                }
            }
            Value::Object(m) => {
                let old = std::mem::take(m);
                for (k, mut v) in old {
                    walk(&mut v, depth + 1);
                    let key = redact_observed_text(&k);
                    let mut target = key.clone();
                    let mut i = 2;
                    while m.contains_key(&target) {
                        target = format!("{key}#{i}");
                        i += 1;
                    }
                    m.insert(target, v);
                }
            }
            _ => {}
        }
    }
    walk(value, 0);
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ObserveLimits {
    pub max_elements: usize,
    pub max_text_chars: usize,
    pub max_frames: usize,
    pub max_selected: usize,
    pub max_name_chars: usize,
    pub max_run_chars: usize,
    pub max_url_chars: usize,
}
impl Default for ObserveLimits {
    fn default() -> Self {
        Self {
            max_elements: 4096,
            max_text_chars: 100_000,
            max_frames: 256,
            max_selected: 64,
            max_name_chars: 1024,
            max_run_chars: 4096,
            max_url_chars: 8192,
        }
    }
}
pub(crate) fn lower_limits(
    requested: Option<&goat2_contracts::screen_relay::ScreenTabObserveLimits>,
) -> ObserveLimits {
    let mut l = ObserveLimits::default();
    if let Some(r) = requested {
        if let Some(n) = r.elements {
            l.max_elements = l.max_elements.min(n as usize);
        }
        if let Some(n) = r.total_chars {
            l.max_text_chars = l.max_text_chars.min(n as usize);
        }
    }
    l
}
fn clean(s: &str, secrets: &[String], url: bool) -> String {
    let mut s = if url {
        redact_url(s)
    } else {
        redact_observed_text(s)
    };
    let mut sorted: Vec<_> = secrets.iter().filter(|s| !s.is_empty()).collect();
    sorted.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    for secret in sorted {
        s = s.replace(secret, "[REDACTED]");
    }
    s
}
fn clamp(s: String, limit: usize, remaining: &mut usize, cut: &mut bool) -> String {
    let mut chars = s.chars();
    let cap = limit.min(*remaining);
    let out: String = chars.by_ref().take(cap).collect();
    let len = out.chars().count();
    *remaining = remaining.saturating_sub(len);
    if chars.next().is_some() {
        *cut = true;
        if cap == 0 {
            out
        } else {
            format!("{out}…[truncated]")
        }
    } else {
        out
    }
}

pub(crate) fn finalize_observation(
    raw: &Value,
    limits: &ObserveLimits,
    secrets: &[String],
) -> (Value, bool) {
    let mut budget = limits.max_text_chars;
    let mut truncated = false;
    let mut reasons: HashMap<String, usize> = HashMap::new();
    let mut add = |reason: &str, n: usize| {
        if n > 0 {
            *reasons.entry(reason.to_string()).or_default() += n;
        }
    };
    let omitted = raw["omittedCap"].as_u64().unwrap_or(0) as usize;
    if omitted > 0 {
        truncated = true;
        add("cap", omitted);
    }
    let title = clamp(
        clean(raw["title"].as_str().unwrap_or(""), secrets, false),
        limits.max_name_chars,
        &mut budget,
        &mut truncated,
    );
    let url = clamp(
        clean(raw["url"].as_str().unwrap_or(""), secrets, true),
        limits.max_url_chars,
        &mut budget,
        &mut truncated,
    );
    let frames_raw = raw["frames"].as_array().cloned().unwrap_or_default();
    let extra = frames_raw.len().saturating_sub(limits.max_frames);
    if extra > 0 {
        truncated = true;
        add("cap", extra);
    }
    let mut frames = Vec::new();
    let mut known = HashSet::new();
    let mut omitted_frames = HashSet::new();
    for f in frames_raw.iter().take(limits.max_frames) {
        let id = f["frameId"].as_str().unwrap_or("").to_string();
        known.insert(id.clone());
        let mut v = json!({"frameId":id,"parentFrameId":f["parentFrameId"]});
        if let Some(reason) = f["omitted"].as_str() {
            omitted_frames.insert(id);
            add(reason, 1);
            v["omitted"] = json!(reason);
        } else if let Some(u) = f["url"].as_str() {
            v["url"] = json!(clamp(
                clean(u, secrets, true),
                limits.max_url_chars,
                &mut budget,
                &mut truncated
            ));
        }
        frames.push(v);
    }
    let items = raw["elements"].as_array().cloned().unwrap_or_default();
    let mut elements = Vec::new();
    for (i, e) in items.iter().enumerate() {
        if elements.len() >= limits.max_elements {
            truncated = true;
            add("cap", items.len() - i);
            break;
        }
        let id = e["frameId"].as_str().unwrap_or("");
        if !known.contains(id) || omitted_frames.contains(id) {
            add(
                if omitted_frames.contains(id) {
                    "cross_origin"
                } else if extra > 0 {
                    "cap"
                } else {
                    "unresolved"
                },
                1,
            );
            continue;
        }
        let mut v = json!({"frameId":id,"backendNodeId":e["backendNodeId"],"parentBackendNodeId":e["parentBackendNodeId"],"role":clean(e["role"].as_str().unwrap_or("generic"),secrets,false)});
        for k in ["states", "level", "bounds"] {
            if let Some(x) = e.get(k) {
                v[k] = x.clone();
            }
        }
        let sensitive = e["sensitive"] == true || e["omitted"] == "sensitive";
        let reason = if sensitive {
            Some("sensitive")
        } else {
            e["omitted"].as_str()
        };
        if let Some(reason) = reason {
            add(reason, 1);
            v["omitted"] = json!(reason);
            if sensitive && e["field"].is_object() {
                let f = &e["field"];
                let mut field = json!({"kind":f["kind"],"filled":f["filled"]});
                if let Some(r) = f.get("required") {
                    field["required"] = r.clone();
                }
                v["field"] = field;
            }
            elements.push(v);
            continue;
        }
        for (key, cap, is_url) in [
            ("name", limits.max_name_chars, false),
            ("text", limits.max_run_chars, false),
            ("href", limits.max_url_chars, true),
        ] {
            if let Some(s) = e[key].as_str() {
                let s = clamp(clean(s, secrets, is_url), cap, &mut budget, &mut truncated);
                if !s.is_empty() {
                    v[key] = json!(s);
                }
            }
        }
        if let Some(f) = e["field"].as_object() {
            let mut field = serde_json::Map::new();
            for k in ["kind", "filled", "required", "checked"] {
                if let Some(x) = f.get(k) {
                    field.insert(k.into(), x.clone());
                }
            }
            if let Some(selected) = f.get("selected").and_then(Value::as_array) {
                if selected.len() > limits.max_selected {
                    truncated = true;
                }
                let labels: Vec<Value> = selected
                    .iter()
                    .take(limits.max_selected)
                    .filter_map(Value::as_str)
                    .map(|s| {
                        json!(clamp(
                            clean(s, secrets, false),
                            limits.max_name_chars,
                            &mut budget,
                            &mut truncated
                        ))
                    })
                    .collect();
                field.insert("selected".into(), json!(labels));
            }
            v["field"] = Value::Object(field);
        }
        elements.push(v);
    }
    let total: usize = reasons.values().sum();
    let mut result = json!({"version":1,"ref":raw["ref"],"surfaceGeneration":raw["surfaceGeneration"],"url":url,"title":title,"frames":frames,"elements":elements,"truncated":truncated,"omitted":{"total":total,"byReason":reasons},"limits":limits});
    if raw["contentType"] == "application/pdf" {
        result["contentType"] = json!("application/pdf");
    }
    if let Some(dialog) = raw.get("dialog").filter(|v| v.is_object()) {
        result["dialog"] = json!({"type":dialog["type"],"message":clamp(clean(dialog["message"].as_str().unwrap_or(""),secrets,false),limits.max_run_chars,&mut budget,&mut truncated)});
        result["truncated"] = json!(truncated);
    }
    (result, truncated)
}
pub(crate) fn build_read_page(obs: &Value, max_chars: Option<u32>) -> Value {
    let text = obs["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.get("omitted").is_none())
        .filter_map(|e| {
            e["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    if e["role"] != "text" {
                        e["name"].as_str()
                    } else {
                        None
                    }
                })
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let max = max_chars.map_or(usize::MAX, |n| n as usize);
    let cut = text.chars().count() > max;
    json!({"url":obs["url"],"title":obs["title"],"text":text.chars().take(max).collect::<String>(),"truncated":obs["truncated"].as_bool().unwrap_or(false)||cut,"omitted":obs["omitted"]})
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedField {
    pub index: usize,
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
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedText {
    pub index: usize,
    pub text: String,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedFrame {
    pub fields: Vec<CollectedField>,
    pub texts: Vec<CollectedText>,
    pub overflow: bool,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct FrameDecision {
    pub show: Vec<usize>,
    pub mask: Vec<usize>,
    pub mask_all_text: bool,
}
fn matches_secret(text: &str, secrets: &[String]) -> bool {
    secrets
        .iter()
        .any(|s| !s.is_empty() && (text == s || (s.len() >= 4 && text.contains(s))))
}
fn unsafe_text(text: &str, secrets: &[String]) -> bool {
    redact_observed_text(text) != text
        || contains_luhn_card_number(text)
        || matches_secret(text, secrets)
}
pub(crate) fn decide_screenshot_frame(frame: &CollectedFrame, secrets: &[String]) -> FrameDecision {
    let show = frame
        .fields
        .iter()
        .filter(|f| {
            let d = FieldDescriptor {
                type_: f.type_.clone(),
                autocomplete: f.autocomplete.clone(),
                name: f.name.clone(),
                id: f.id.clone(),
                aria_label: f.aria_label.clone(),
                placeholder: f.placeholder.clone(),
                title: f.title.clone(),
                label_texts: f.label_texts.clone(),
                value: Some(f.value.clone()),
                masked_by_css: f.masked_by_css,
            };
            !is_sensitive_field(&d) && !unsafe_text(&f.value, secrets)
        })
        .map(|f| f.index)
        .collect();
    let mask = frame
        .texts
        .iter()
        .filter(|t| unsafe_text(&t.text, secrets))
        .map(|t| t.index)
        .collect();
    FrameDecision {
        show,
        mask,
        mask_all_text: frame.overflow,
    }
}
#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
