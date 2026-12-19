//! Observation finalization, limits enforcement, cross-frame split-fragment redaction,
//! exact numeric field value preservation, and read-page formatting split from `redact.rs`.

use super::{ROLES, is_sensitive_subframe_url, redact_observed_text, redact_url};
use crate::direct_cdp::sensitive_redaction::{
    redact_cross_frame_fragments, redact_normalized_secrets,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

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

pub(super) fn secret_needles(secret: &str) -> Vec<String> {
    let encoded: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
    vec![secret.to_owned(), encoded.replace('+', "%20"), encoded]
}

pub(super) fn clean(s: &str, secrets: &[String], url: bool) -> String {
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
                    if crate::direct_cdp::dynamic_secrets::word_boundaries(&s, start, next) {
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
    redact_normalized_secrets(&s, secrets, "[REDACTED]")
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
            let kind = field_kind(f.get("kind").unwrap_or(&Value::Null));
            let mut field = serde_json::Map::new();
            field.insert("kind".into(), json!(kind));
            field.insert(
                "filled".into(),
                json!(f.get("filled").and_then(Value::as_bool).unwrap_or(false)),
            );
            for k in ["required", "checked"] {
                if let Some(x) = f.get(k).and_then(Value::as_bool) {
                    field.insert(k.into(), json!(x));
                }
            }
            // Preserve exact DOM `el.value` string for non-sensitive `<input type="number|range">`
            // so 64-bit integer values never suffer Chromium 32-bit float precision loss.
            if matches!(kind, "number" | "range")
                && let Some(raw_num) = f.get("value").and_then(Value::as_str)
                && !raw_num.is_empty()
            {
                let safe_num = clamp(
                    clean(raw_num, secrets, false),
                    limits.max_name_chars,
                    &mut budget,
                    &mut truncated,
                );
                if !safe_num.is_empty() {
                    field.insert("value".into(), json!(safe_num));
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
    let _ = redact_cross_frame_fragments(&mut elements, secrets, "[REDACTED]");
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
