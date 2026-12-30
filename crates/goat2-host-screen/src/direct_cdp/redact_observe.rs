//! Observation finalization, limits enforcement, cross-frame split-fragment redaction,
//! exact numeric field value preservation, and read-page formatting split from `redact.rs`.

use super::{ROLES, is_sensitive_subframe_url, redact_observed_with, redact_url_with};
use crate::direct_cdp::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use crate::direct_cdp::sensitive_redaction::redact_cross_frame_fragments;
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

impl ObserveLimits {
    /// Drops the elements `keep` refuses from a finalized observation, and what it counted as omitted for them.
    pub(crate) fn retain(observation: &mut Value, mut keep: impl FnMut(&Value) -> bool) {
        let mut dropped: Vec<String> = Vec::new();
        if let Some(elements) = observation["elements"].as_array_mut() {
            elements.retain(|el| {
                let kept = keep(el);
                if !kept && let Some(reason) = el["omitted"].as_str() {
                    dropped.push(reason.to_owned());
                }
                kept
            });
        }
        let omitted = &mut observation["omitted"];
        for reason in dropped {
            let total = omitted["total"].as_u64().unwrap_or(0);
            omitted["total"] = json!(total.saturating_sub(1));
            match omitted["byReason"][&reason].as_u64() {
                Some(count) if count > 1 => omitted["byReason"][&reason] = json!(count - 1),
                _ => {
                    if let Some(reasons) = omitted["byReason"].as_object_mut() {
                        reasons.remove(&reason);
                    }
                }
            }
        }
    }

    /// Marks an observation as cut by extra elements.
    pub(crate) fn count_cut(observation: &mut Value, extra: usize) {
        observation["truncated"] = json!(true);
        let omitted = &mut observation["omitted"];
        let more = |count: &Value| json!(count.as_u64().unwrap_or(0).saturating_add(extra as u64));
        omitted["total"] = more(&omitted["total"]);
        omitted["byReason"]["cap"] = more(&omitted["byReason"]["cap"]);
    }

    /// Cuts an observation that was finalized without lower limits to these, as [finalize_observation] does. What the
    /// caller's limits leave out has been there for the redaction. Returns whether the observation is cut.
    pub(crate) fn cut(&self, observation: &mut Value) -> bool {
        let limits = self;
        let count = observation["elements"].as_array().map_or(0, Vec::len);
        let extra = count.saturating_sub(limits.max_elements);
        let mut at = 0;
        Self::retain(observation, |_| {
            at += 1;
            at <= limits.max_elements
        });
        let mut truncated = observation["truncated"] == true;
        let mut budget = limits.max_text_chars;
        // Whether the shared budget, and not a text's own limit, has shortened something.
        let spent = std::cell::Cell::new(false);
        let mut whole = 0;
        let mut clip = |value: &mut Value, cap: usize| {
            if let Value::String(text) = value {
                spent.set(spent.get() || budget < cap && text.chars().nth(budget).is_some());
                *text = clamp(std::mem::take(text), cap, &mut budget, &mut truncated);
            }
        };
        clip(&mut observation["title"], limits.max_name_chars);
        clip(&mut observation["url"], limits.max_url_chars);
        for frame in observation["frames"].as_array_mut().into_iter().flatten() {
            if let Some(url) = frame.get_mut("url") {
                clip(url, limits.max_url_chars);
            }
        }
        if let Some(elements) = observation["elements"].as_array_mut() {
            for element in elements.iter_mut().filter_map(Value::as_object_mut) {
                for (key, cap) in [
                    ("name", limits.max_name_chars),
                    ("text", limits.max_run_chars),
                    ("href", limits.max_url_chars),
                ] {
                    if let Some(value) = element.get_mut(key) {
                        clip(value, cap);
                    }
                    if element.get(key).is_some_and(|value| value == "") {
                        element.remove(key);
                    }
                }
                let Some(field) = element.get_mut("field").and_then(Value::as_object_mut) else {
                    whole += usize::from(!spent.get());
                    continue;
                };
                if let Some(value) = field.get_mut("value") {
                    clip(value, limits.max_name_chars);
                }
                if field.get("value").is_some_and(|value| value == "") {
                    field.remove("value");
                }
                for label in field
                    .get_mut("selected")
                    .and_then(Value::as_array_mut)
                    .into_iter()
                    .flatten()
                {
                    clip(label, limits.max_name_chars);
                }
                whole += usize::from(!spent.get());
            }
        }
        if let Some(message) = observation.pointer_mut("/dialog/message") {
            clip(message, limits.max_run_chars);
        }
        if extra > 0 {
            truncated = true;
            Self::count_cut(observation, extra);
        }
        observation["limits"] = json!(limits);
        observation["wholeElements"] = json!(whole);
        observation["truncated"] = json!(truncated);
        truncated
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

/// The static rules, then the tab's known values in every form [DynamicSecretRedactor] searches.
pub(super) fn clean(s: &str, redactor: Option<&DynamicSecretRedactor>, url: bool) -> String {
    if url {
        redact_url_with(s, redactor)
    } else {
        redact_observed_with(s, redactor)
    }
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
    secrets: &DynamicSecrets,
) -> (Value, bool) {
    let redactor = DynamicSecretRedactor::strict(secrets);
    let redactor = redactor.as_ref();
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
        clean(raw["title"].as_str().unwrap_or(""), redactor, false),
        limits.max_name_chars,
        &mut budget,
        &mut truncated,
    );
    let url = clamp(
        clean(raw["url"].as_str().unwrap_or(""), redactor, true),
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
            .map(|s| clean(s, redactor, false));
        let mut v = json!({"frameId":clean(&id, redactor, false),"parentFrameId":parent});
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
                clean(u, redactor, true),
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
        let mut v = json!({"frameId":clean(id, redactor, false),"backendNodeId":node,"parentBackendNodeId":e["parentBackendNodeId"].as_u64(),"role":role});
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
                let s = clamp(clean(s, redactor, is_url), cap, &mut budget, &mut truncated);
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
                    clean(raw_num, redactor, false),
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
                            clean(s, redactor, false),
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
    if let Some(redactor) = redactor {
        let _ =
            redact_cross_frame_fragments(&mut elements, &redactor.secret_values(), "[REDACTED]");
    }
    let total: usize = reasons.values().fold(0usize, |a, b| a.saturating_add(*b));
    let reference = json!({"threadId":clean(raw["ref"]["threadId"].as_str().unwrap_or(""), redactor, false).chars().take(256).collect::<String>(),"tabId":clean(raw["ref"]["tabId"].as_str().unwrap_or(""), redactor, false).chars().take(256).collect::<String>(),"generation":raw["ref"]["generation"].as_u64().unwrap_or(0)});
    let mut result = json!({"version":1,"ref":reference,"surfaceGeneration":raw["surfaceGeneration"].as_u64().unwrap_or(0),"url":url,"title":title,"frames":frames,"elements":elements,"truncated":truncated,"omitted":{"total":total,"byReason":reasons},"limits":limits});
    if raw["contentType"] == "application/pdf" {
        result["contentType"] = json!("application/pdf");
    }
    if let Some(dialog) = raw.get("dialog").filter(|v| v.is_object()) {
        let mut dlg = json!({"type":dialog["type"].as_str().filter(|s| ["alert","confirm","prompt","beforeunload"].contains(s)).unwrap_or("alert"),"message":clamp(clean(dialog["message"].as_str().unwrap_or(""),redactor,false),limits.max_run_chars,&mut budget,&mut truncated)});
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

/// One line of a page read as text.
struct PageRow<'a> {
    frame: &'a Value,
    body: &'a str,
    /// The level of a heading.
    heading: Option<usize>,
    is_link: bool,
    href: Option<&'a str>,
}

impl<'a> PageRow<'a> {
    fn of(element: &'a Value) -> Option<Self> {
        if element.get("omitted").is_some() {
            return None;
        }
        let words = |key: &str| {
            let text = element[key].as_str().map(str::trim);
            text.filter(|text| !text.is_empty())
        };
        let role = &element["role"];
        let level = || element["level"].as_u64().unwrap_or(2).clamp(1, 6) as usize;
        Some(Self {
            frame: &element["frameId"],
            body: words("text").or_else(|| words("name").filter(|_| role != "text"))?,
            heading: (role == "heading").then(level),
            is_link: role == "link",
            href: element["href"]
                .as_str()
                .filter(|h| role == "link" && !h.is_empty()),
        })
    }

    /// Whether the next row only repeats this one: a heading that is a link comes as both, one inside the other, and
    /// a card often links its picture and its title to the same page. Takes over what it adds.
    fn absorbs(&mut self, next: &Self) -> bool {
        let titled = |row: &Self| row.heading.is_some() || row.is_link;
        if self.body != next.body || self.frame != next.frame || !titled(self) || !titled(next) {
            return false;
        }
        if self.is_link && next.is_link && self.href != next.href {
            return false;
        }
        self.heading = self.heading.or(next.heading);
        self.is_link |= next.is_link;
        self.href = self.href.or(next.href);
        true
    }

    fn line(&self, markdown: bool) -> String {
        if !markdown {
            return self.body.to_owned();
        }
        let label = match self.href {
            Some(href) => format!("[{}]({href})", self.body),
            None => self.body.to_owned(),
        };
        match self.heading {
            Some(level) => format!("{} {label}", "#".repeat(level)),
            None => label,
        }
    }
}

pub(crate) fn build_read_page_with_options(
    obs: &Value,
    format: &str,
    offset: usize,
    max_chars: Option<u32>,
) -> Value {
    let markdown = format == "markdown";
    let mut rows: Vec<PageRow> = Vec::new();
    for row in obs["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(PageRow::of)
    {
        if !rows.last_mut().is_some_and(|last| last.absorbs(&row)) {
            rows.push(row);
        }
    }
    let lines: Vec<String> = rows.iter().map(|row| row.line(markdown)).collect();
    let text = lines.join("\n");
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
