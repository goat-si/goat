//! Redaction for observed page data and screenshot decisions.
use goat2_host_secrets::redact::{self, FieldAttributes};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
const ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "blockquote",
    "button",
    "canvas",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "image",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
    "StaticText",
    "LineBreak",
    "text",
    "iframe",
    "Iframe",
    "RootWebArea",
    "WebArea",
    "LabelText",
    "ListMarker",
];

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
pub(crate) fn is_sensitive_subframe_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let first = host.split('.').next().unwrap_or("");
    [
        "auth", "login", "signin", "sso", "oauth", "account", "accounts", "id", "checkout", "pay",
        "billing", "vault",
    ]
    .contains(&first)
        || goat2_host_secrets::blocked_hosts::is_blocked_host(host).is_some()
}
/// Fixed 8-bullet mask replacing password bullet runs in AX trees and observed text so password
/// length never leaks through observations (PRD Part 6 §7.2).
pub const FIXED_PASSWORD_MASK: &str =
    "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// Chromium masks a hidden password with one glyph per character: U+2022 on macOS and Linux,
/// U+25CF on Windows and the `-webkit-text-security` shapes (U+25E6, U+25A0); U+2219 as the desktop
/// observation's mask glyphs (browser-core `maskPasswordBullets`, used by ObservationDraftBuilder.ts).
fn is_password_bullet(ch: char) -> bool {
    matches!(
        ch,
        '\u{2022}' | '\u{2219}' | '\u{25A0}' | '\u{25CF}' | '\u{25E6}'
    )
}

/// Replaces any contiguous run of 2 or more password mask bullets (`•`, `●`, `◦`, `■`) with the
/// fixed 8-character [`FIXED_PASSWORD_MASK`]. Single bullets (e.g. `"Home • Docs"`, `"● Live"`)
/// are left intact so ordinary webpage separators are never corrupted; 1-char protected AX password
/// fields are masked separately by the `is_protected && !text.is_empty()` branch.
pub(crate) fn mask_password_bullets(raw: &str) -> String {
    mask_bullet_runs(raw, 2)
}

/// [mask_password_bullets] with the shortest run that is masked: 2 in page text, 1 on a protected
/// (password) node, where a single glyph is a one-character password.
fn mask_bullet_runs(raw: &str, min_run: usize) -> String {
    if !raw.chars().any(is_password_bullet) {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if is_password_bullet(ch) {
            let mut run_len = 1usize;
            while chars.peek().copied().is_some_and(is_password_bullet) {
                let _ = chars.next();
                run_len += 1;
            }
            if run_len >= min_run {
                out.push_str(FIXED_PASSWORD_MASK);
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Masks password bullet runs and protected/password node values across `Accessibility.*` CDP
/// payloads using fixed 8-character masking: `{ "nodes": [...] }` (getFullAXTree, getPartialAXTree,
/// queryAXTree, getChildAXNodes, getAXNodeAndAncestors) and `{ "node" }` (getRootAXNode).
#[allow(dead_code)] // reason: wired by ChromeExtensionEngine AX observation in PR E4
pub(crate) fn redact_ax_tree_passwords(ax_tree: &mut Value) {
    let Some(holder) = ax_tree.as_object_mut() else {
        return;
    };
    let mut all: Vec<&mut Value> = Vec::new();
    for (key, value) in holder.iter_mut() {
        match (key.as_str(), value) {
            ("nodes", Value::Array(nodes)) => all.extend(nodes.iter_mut()),
            ("node", node @ Value::Object(_)) => all.push(node),
            _ => {}
        }
    }
    for node in all {
        let is_protected = node
            .get("properties")
            .and_then(Value::as_array)
            .is_some_and(|props| {
                props.iter().any(|prop| {
                    let name = prop.get("name").and_then(Value::as_str).unwrap_or("");
                    let val_bool = prop
                        .pointer("/value/value")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let val_str = prop
                        .pointer("/value/value")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    (name == "protected" && val_bool)
                        || (name == "roleDescription"
                            && val_str.to_ascii_lowercase().contains("password"))
                })
            });

        let min_run = if is_protected { 1 } else { 2 };
        for field in ["value", "name", "description"] {
            if let Some(s) = node.pointer_mut(&format!("/{field}/value"))
                && let Some(text) = s.as_str()
            {
                if is_protected && !text.is_empty() && field == "value" {
                    *s = Value::String(FIXED_PASSWORD_MASK.to_owned());
                } else if text.chars().any(is_password_bullet) {
                    *s = Value::String(mask_bullet_runs(text, min_run));
                }
            }
        }
        if let Some(props) = node.get_mut("properties").and_then(Value::as_array_mut) {
            for prop in props {
                if let Some(s) = prop.pointer_mut("/value/value")
                    && let Some(text) = s.as_str()
                    && text.chars().any(is_password_bullet)
                {
                    *s = Value::String(mask_bullet_runs(text, min_run));
                }
            }
        }
    }
}

pub(crate) fn redact_observed_text(raw: &str) -> String {
    let bullet_masked = mask_password_bullets(raw);
    let raw = bullet_masked.as_str();
    if contains_luhn_card_number(raw) {
        return "[REDACTED]".into();
    }
    let mut out = String::new();
    for part in raw.split_inclusive(char::is_whitespace) {
        if let Some(sep) = part.find("://") {
            let start = part[..sep]
                .char_indices()
                .rev()
                .find(|(_, c)| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let end = part[sep + 3..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | '`')
                })
                .map_or(part.len(), |i| sep + 3 + i);
            out.push_str(&part[..start]);
            out.push_str(&redact_url(&part[start..end]));
            out.push_str(&part[end..]);
        } else if part.to_ascii_lowercase().starts_with("data:") {
            out.push_str(&redact_url(part.trim_end()));
            out.push_str(&part[part.trim_end().len()..]);
        } else {
            out.push_str(part);
        }
    }
    redact::redact_text(&out)
}
/// Answers how many values past the depth cap were replaced by `"[max-depth]"`.
pub(crate) fn redact_unknown_value(value: &mut Value) -> usize {
    fn walk(v: &mut Value, depth: usize, cut: &mut usize) {
        if depth > 16 {
            *v = json!("[max-depth]");
            *cut += 1;
            return;
        }
        match v {
            Value::String(s) => *s = redact_observed_text(s),
            Value::Array(a) => {
                for v in a {
                    walk(v, depth + 1, cut);
                }
            }
            Value::Object(m) => {
                let old = std::mem::take(m);
                for (k, mut v) in old {
                    walk(&mut v, depth + 1, cut);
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
    let mut cut = 0;
    walk(value, 0, &mut cut);
    cut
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
    let mut sorted: Vec<_> = secrets.iter().filter(|s| !s.trim().is_empty()).collect();
    sorted.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    for secret in sorted {
        for needle in secret_needles(secret) {
            if needle.len() >= 4 {
                s = s.replace(&needle, "[REDACTED]");
            } else {
                let mut result = String::new();
                let mut end = 0;
                for (start, _) in s.match_indices(&needle) {
                    let next = start + needle.len();
                    if super::dynamic_secrets::word_boundaries(&s, start, next) {
                        result.push_str(&s[end..start]);
                        result.push_str("[REDACTED]");
                        end = next;
                    }
                }
                result.push_str(&s[end..]);
                s = result;
            }
        }
    }
    s
}
fn secret_needles(secret: &str) -> Vec<String> {
    let encoded: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
    vec![secret.to_owned(), encoded.replace('+', "%20"), encoded]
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
            let count = reasons.entry(reason.to_string()).or_default();
            *count = count.saturating_add(n);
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
    let frames_raw = raw["frames"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let extra = frames_raw.len().saturating_sub(limits.max_frames);
    if extra > 0 {
        truncated = true;
        add("cap", extra);
    }
    let mut frames = Vec::new();
    let mut known = HashSet::new();
    let mut omitted_frames = HashSet::new();
    for f in frames_raw.iter().take(limits.max_frames) {
        let Some(id) = f["frameId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
        else {
            add("unresolved", 1);
            continue;
        };
        let id = id.to_string();
        known.insert(id.clone());
        let parent = f["parentFrameId"]
            .as_str()
            .filter(|s| s.len() <= 256)
            .map(|s| clean(s, secrets, false));
        let mut v = json!({"frameId":clean(&id, secrets, false),"parentFrameId":parent});
        let sensitive_frame = f["parentFrameId"].as_str().is_some()
            && f["url"].as_str().is_some_and(is_sensitive_subframe_url);
        if let Some(reason) = f["omitted"]
            .as_str()
            .filter(|r| ["cross_origin", "unresolved"].contains(r))
            .or(if sensitive_frame {
                Some("cross_origin")
            } else {
                None
            })
        {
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
    let items = raw["elements"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut elements = Vec::new();
    for (i, e) in items.iter().enumerate() {
        if i >= limits.max_elements {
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
        let Some(node) = e["backendNodeId"].as_u64() else {
            add("unresolved", 1);
            continue;
        };
        let role = e["role"]
            .as_str()
            .filter(|s| ROLES.contains(s))
            .unwrap_or("generic");
        let mut v = json!({"frameId":clean(id, secrets, false),"backendNodeId":node,"parentBackendNodeId":e["parentBackendNodeId"].as_u64(),"role":role});
        let states: Vec<_> = e["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| {
                [
                    "active",
                    "checked",
                    "mixed",
                    "disabled",
                    "expanded",
                    "collapsed",
                    "pressed",
                    "selected",
                    "focused",
                    "pointer",
                    "occluded",
                    "offscreen",
                    "readonly",
                    "required",
                    "invalid",
                    "modal",
                ]
                .contains(s)
            })
            .take(16)
            .collect();
        if !states.is_empty() {
            v["states"] = json!(states);
        }
        if let Some(level) = e["level"].as_u64().filter(|n| (1..=6).contains(n)) {
            v["level"] = json!(level);
        }
        if let Some(bounds) = e["bounds"].as_object() {
            let nums: Option<Vec<f64>> = ["x", "y", "width", "height"]
                .iter()
                .map(|k| bounds.get(*k)?.as_f64().filter(|n| n.is_finite()))
                .collect();
            if let Some(n) = nums {
                v["bounds"] = json!({"x":n[0],"y":n[1],"width":n[2],"height":n[3]});
            }
        }
        let sensitive = e["sensitive"] == true || e["omitted"] == "sensitive";
        let reason = if sensitive {
            Some("sensitive")
        } else {
            e["omitted"].as_str().filter(|r| {
                [
                    "cross_origin",
                    "closed_shadow",
                    "unresolved",
                    "cap",
                    "strict",
                ]
                .contains(r)
            })
        };
        if let Some(reason) = reason {
            add(reason, 1);
            v["omitted"] = json!(reason);
            if sensitive && e["field"].is_object() {
                let f = &e["field"];
                let mut field = json!({"kind":field_kind(&f["kind"]),"filled":f["filled"].as_bool().unwrap_or(false)});
                if let Some(r) = f["required"].as_bool() {
                    field["required"] = json!(r);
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
            field.insert(
                "kind".into(),
                json!(field_kind(f.get("kind").unwrap_or(&Value::Null))),
            );
            field.insert(
                "filled".into(),
                json!(f.get("filled").and_then(Value::as_bool).unwrap_or(false)),
            );
            for k in ["required", "checked"] {
                if let Some(x) = f.get(k).and_then(Value::as_bool) {
                    field.insert(k.into(), json!(x));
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
    let total: usize = reasons.values().fold(0usize, |a, b| a.saturating_add(*b));
    let reference = json!({"threadId":clean(raw["ref"]["threadId"].as_str().unwrap_or(""), secrets, false).chars().take(256).collect::<String>(),"tabId":clean(raw["ref"]["tabId"].as_str().unwrap_or(""), secrets, false).chars().take(256).collect::<String>(),"generation":raw["ref"]["generation"].as_u64().unwrap_or(0)});
    let mut result = json!({"version":1,"ref":reference,"surfaceGeneration":raw["surfaceGeneration"].as_u64().unwrap_or(0),"url":url,"title":title,"frames":frames,"elements":elements,"truncated":truncated,"omitted":{"total":total,"byReason":reasons},"limits":limits});
    if raw["contentType"] == "application/pdf" {
        result["contentType"] = json!("application/pdf");
    }
    if let Some(dialog) = raw.get("dialog").filter(|v| v.is_object()) {
        let mut dlg = json!({"type":dialog["type"].as_str().filter(|s| ["alert","confirm","prompt","beforeunload"].contains(s)).unwrap_or("alert"),"message":clamp(clean(dialog["message"].as_str().unwrap_or(""),secrets,false),limits.max_run_chars,&mut budget,&mut truncated)});
        if let Some(seq) = dialog.get("seq").and_then(Value::as_u64) {
            dlg["seq"] = json!(seq);
        }
        result["dialog"] = dlg;
        result["truncated"] = json!(truncated);
    }
    (result, truncated)
}
fn field_kind(v: &Value) -> &str {
    v.as_str()
        .filter(|s| {
            [
                "text",
                "password",
                "email",
                "number",
                "tel",
                "url",
                "search",
                "date",
                "textarea",
                "contenteditable",
                "select",
                "checkbox",
                "radio",
                "range",
                "file",
                "other",
            ]
            .contains(s)
        })
        .unwrap_or("other")
}
pub(crate) fn build_read_page_with_options(
    obs: &Value,
    format: &str,
    offset: usize,
    max_chars: Option<u32>,
) -> Value {
    let markdown = format == "markdown";
    let text = obs["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.get("omitted").is_none())
        .filter_map(|e| {
            let body = e["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    if e["role"] != "text" {
                        e["name"].as_str()
                    } else {
                        None
                    }
                })?
                .trim();
            if body.is_empty() {
                return None;
            }
            if markdown && e["role"] == "heading" {
                let lvl = e["level"].as_u64().unwrap_or(2).clamp(1, 6) as usize;
                return Some(format!("{} {body}", "#".repeat(lvl)));
            }
            if markdown
                && e["role"] == "link"
                && let Some(href) = e["href"].as_str().filter(|h| !h.is_empty())
            {
                return Some(format!("[{body}]({href})"));
            }
            Some(body.to_owned())
        })
        .collect::<Vec<_>>()
        .join("\n");
    let total_chars = text.chars().count();
    let max = max_chars.map_or(usize::MAX, |n| n as usize);
    let sliced: String = text.chars().skip(offset).take(max).collect();
    let sliced_len = sliced.chars().count();
    let next_offset = offset.saturating_add(sliced_len);
    let has_more = next_offset < total_chars;
    let obs_truncated = obs["truncated"].as_bool().unwrap_or(false);
    let mut out = json!({
        "url": obs["url"],
        "title": obs["title"],
        "format": format,
        "text": sliced,
        "truncated": obs_truncated || has_more,
        "omitted": obs["omitted"],
    });
    if offset > 0 || has_more {
        out["offset"] = json!(offset);
        out["hasMore"] = json!(has_more);
        if has_more {
            out["nextOffset"] = json!(next_offset);
        }
    }
    out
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
    /// Where the run starts on screen (its first box, CSS px): left, top and line height.
    pub at: Option<(f64, f64, f64)>,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct CollectedFrame {
    pub fields: Vec<CollectedField>,
    pub texts: Vec<CollectedText>,
    pub overflow: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameDecision {
    pub show: Vec<usize>,
    pub mask: Vec<usize>,
    pub mask_all_text: bool,
}
fn matches_secret(text: &str, secrets: &[String]) -> bool {
    secrets
        .iter()
        .filter(|s| !s.trim().is_empty())
        .flat_map(|s| secret_needles(s))
        .any(|s| {
            text.match_indices(&s).any(|(start, _)| {
                s.len() >= 4
                    || super::dynamic_secrets::word_boundaries(text, start, start + s.len())
            })
        })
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
        .collect::<Vec<_>>();
    // A secret split across adjacent text runs (spans, inline nodes) is invisible to the per-run
    // check: the runs not already masked are joined (with and without a space between them) and
    // checked once more; a match that no single run explains masks every text run.
    let rest: Vec<&str> = frame
        .texts
        .iter()
        .filter(|t| !mask.contains(&t.index))
        .map(|t| t.text.as_str())
        .collect();
    let split_secret = unsafe_text(&rest.concat(), secrets)
        || unsafe_text(&rest.join(" "), secrets)
        || visual_order_unsafe(frame, &mask, secrets);
    FrameDecision {
        show,
        mask,
        mask_all_text: frame.overflow || split_secret,
    }
}

/// The unmasked runs in reading order on screen (row by row, left to right; runs whose boxes share
/// a line are one row), joined and checked: fragments that render side by side but sit apart in
/// the DOM are caught too. A run without a box cannot be placed: the check then fails closed.
fn visual_order_unsafe(frame: &CollectedFrame, masked: &[usize], secrets: &[String]) -> bool {
    let mut placed: Vec<(f64, f64, f64, &str)> = Vec::new();
    for text in frame.texts.iter().filter(|t| !masked.contains(&t.index)) {
        let Some((x, y, h)) = text
            .at
            .filter(|(x, y, h)| x.is_finite() && y.is_finite() && h.is_finite())
        else {
            return true;
        };
        placed.push((x, y, h, &text.text));
    }
    placed.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    let mut rows: Vec<Vec<(f64, &str)>> = Vec::new();
    let mut row_top = f64::NEG_INFINITY;
    let mut row_height = 0.0f64;
    for (x, y, h, text) in placed {
        if rows.is_empty() || y - row_top > row_height.max(h) / 2.0 {
            rows.push(Vec::new());
            row_top = y;
            row_height = h;
        }
        if let Some(row) = rows.last_mut() {
            row.push((x, text));
        }
    }
    let lines: Vec<String> = rows
        .into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
            row.into_iter().map(|(_, t)| t).collect::<Vec<_>>().concat()
        })
        .collect();
    unsafe_text(&lines.concat(), secrets) || unsafe_text(&lines.join(" "), secrets)
}
#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
