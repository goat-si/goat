//! Observation finalization, limits enforcement, cross-frame split-fragment redaction,
//! exact numeric field value preservation, and read-page formatting split from `redact.rs`.

use super::{ROLES, is_sensitive_subframe_url, redact_observed_with, redact_url_with};
use crate::direct_cdp::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use crate::direct_cdp::sensitive_redaction::redact_cross_frame_fragments;
use serde::Serialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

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

    /// Leaves the main part of a page that has one with words, and otherwise everything but its navigation and footer.
    /// What no part is known for stays: frames of other sites and closed shadow roots.
    pub(crate) fn keep_main(observation: &mut Value) {
        let speaks = |el: &Value| {
            let mut words = ["text", "name"].iter().filter_map(|key| el[*key].as_str());
            words.any(|words| words.chars().any(char::is_alphanumeric))
        };
        let is_in = |el: &Value, region: &str| el["flow"]["region"] == region;
        let all = observation["elements"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        if all.iter().any(|el| is_in(el, "main") && speaks(el)) {
            Self::retain(observation, |el| {
                el["flow"].is_null() || is_in(el, "main") || is_in(el, "live")
            });
            observation["part"] = json!("main");
        } else if all.iter().any(|el| !is_in(el, "side") && speaks(el)) {
            Self::retain(observation, |el| !is_in(el, "side"));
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
        let mut last_link = None;
        if let Some(elements) = observation["elements"].as_array_mut() {
            for element in elements.iter_mut().filter_map(Value::as_object_mut) {
                let link = element.get("flow").and_then(|flow| flow["link"].as_u64());
                // Every text of a link has its address, which counts once.
                let counted = link.is_some() && link == last_link;
                last_link = link;
                for (key, cap) in [
                    ("name", limits.max_name_chars),
                    ("text", limits.max_run_chars),
                    ("href", limits.max_url_chars),
                ] {
                    if let Some(value) = element.get_mut(key).filter(|_| key != "href" || !counted)
                    {
                        clip(value, cap);
                    }
                    if element.get(key).is_some_and(|value| value == "") {
                        element.remove(key);
                    }
                }
                if let Some(field) = element.get_mut("field").and_then(Value::as_object_mut) {
                    if let Some(value) = field.get_mut("value") {
                        clip(value, limits.max_name_chars);
                    }
                    if field.get("value").is_some_and(|value| value == "") {
                        field.remove("value");
                    }
                    let labels = field.get_mut("selected").and_then(Value::as_array_mut);
                    for label in labels.into_iter().flatten() {
                        clip(label, limits.max_name_chars);
                    }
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
    let more = chars.next().is_some();
    *cut |= more;
    if more && cap > 0 {
        format!("{out}…[truncated]")
    } else {
        out
    }
}

const STATES: &str = "active checked mixed disabled expanded collapsed pressed selected focused pointer \
    occluded offscreen readonly required invalid modal";
const KINDS: &str = "text password email number tel url search date textarea contenteditable select checkbox \
    radio range file other";

pub(crate) fn finalize_observation(
    raw: &Value,
    limits: &ObserveLimits,
    secrets: &DynamicSecrets,
) -> (Value, bool) {
    let redactor = DynamicSecretRedactor::strict(secrets);
    let redactor = redactor.as_ref();
    let mut budget = limits.max_text_chars;
    let mut truncated = raw["textCut"] == true;
    let mut reasons: HashMap<String, usize> = HashMap::new();
    let mut add = |reason: &str, n: usize| {
        if n > 0 {
            let count = reasons.entry(reason.to_string()).or_default();
            *count = count.saturating_add(n);
        }
    };
    let omitted = raw["omittedCap"].as_u64().unwrap_or(0) as usize;
    truncated |= omitted > 0;
    add("cap", omitted);
    let title = clean(raw["title"].as_str().unwrap_or(""), redactor, false);
    let title = clamp(title, limits.max_name_chars, &mut budget, &mut truncated);
    let url = clean(raw["url"].as_str().unwrap_or(""), redactor, true);
    let url = clamp(url, limits.max_url_chars, &mut budget, &mut truncated);
    let frames_raw = raw["frames"].as_array().map_or(&[][..], Vec::as_slice);
    let extra = frames_raw.len().saturating_sub(limits.max_frames);
    truncated |= extra > 0;
    add("cap", extra);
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
            .or(sensitive_frame.then_some("cross_origin"))
        {
            omitted_frames.insert(id);
            add(reason, 1);
            v["omitted"] = json!(reason);
        } else if let Some(u) = f["url"].as_str() {
            let u = clean(u, redactor, true);
            v["url"] = json!(clamp(u, limits.max_url_chars, &mut budget, &mut truncated));
        }
        frames.push(v);
    }
    let items = raw["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let mut elements = Vec::new();
    let masked_texts = masked_texts(raw, redactor);
    for (i, e) in items.iter().enumerate() {
        if i >= limits.max_elements {
            truncated = true;
            add("cap", items.len() - i);
            break;
        }
        let id = e["frameId"].as_str().unwrap_or("");
        if !known.contains(id) || omitted_frames.contains(id) {
            let reason = match omitted_frames.contains(id) {
                true => "cross_origin",
                false if extra > 0 => "cap",
                false => "unresolved",
            };
            add(reason, 1);
            continue;
        }
        let Some(node) = e["backendNodeId"].as_u64() else {
            add("unresolved", 1);
            continue;
        };
        let role = e["role"].as_str().filter(|s| ROLES.contains(s));
        let role = role.unwrap_or("generic");
        let mut v = json!({"frameId":clean(id, redactor, false),"backendNodeId":node,"parentBackendNodeId":e["parentBackendNodeId"].as_u64(),"role":role});
        let states = e["states"].as_array().into_iter().flatten();
        let states: Vec<_> = states
            .filter_map(Value::as_str)
            .filter(|s| STATES.split(' ').any(|known| known == *s))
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
            let read = key == "text" || key == "name" && e["text"].is_null();
            let masked = masked_texts.get(&i).filter(|_| read);
            if let Some(s) = masked.map(String::as_str).or_else(|| e[key].as_str()) {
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
            let filled = f.get("filled").and_then(Value::as_bool);
            field.insert("filled".into(), json!(filled.unwrap_or(false)));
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
                let safe_num = clean(raw_num, redactor, false);
                let safe_num = clamp(safe_num, limits.max_name_chars, &mut budget, &mut truncated);
                if !safe_num.is_empty() {
                    field.insert("value".into(), json!(safe_num));
                }
            }
            if let Some(selected) = f.get("selected").and_then(Value::as_array) {
                truncated |= selected.len() > limits.max_selected;
                let labels = selected.iter().take(limits.max_selected);
                let labels: Vec<Value> = labels
                    .filter_map(Value::as_str)
                    .map(|s| {
                        let s = clean(s, redactor, false);
                        json!(clamp(s, limits.max_name_chars, &mut budget, &mut truncated))
                    })
                    .collect();
                field.insert("selected".into(), json!(labels));
            }
            v["field"] = Value::Object(field);
        }
        if e["flow"].is_object() {
            v["flow"] = page_flow(&e["flow"], redactor);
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
    let known = v
        .as_str()
        .filter(|s| KINDS.split(' ').any(|kind| kind == *s));
    known.unwrap_or("other")
}

/// Where a text of a read is on its page: ids and numbers only, so that no word gets past the redaction in here.
fn page_flow(flow: &Value, redactor: Option<&DynamicSecretRedactor>) -> Value {
    let mut place = json!({});
    for key in [
        "block", "link", "item", "depth", "ordinal", "table", "row", "col", "pre", "gap",
    ] {
        // The page chooses the number of a list item.
        let shown =
            |n: &u64| key != "ordinal" || clean(&n.to_string(), redactor, false) == n.to_string();
        if let Some(n) = flow[key].as_u64().filter(shown) {
            place[key] = json!(n);
        }
    }
    if let Some(region) = flow["region"].as_str() {
        let known = ["main", "live"].contains(&region);
        place["region"] = json!(if known { region } else { "side" });
    }
    place
}

/// Whether two elements of a read share this part of the page.
fn share(a: &Value, b: &Value, part: &str) -> bool {
    a["flow"][part].is_u64() && a["flow"][part] == b["flow"][part] && a["frameId"] == b["frameId"]
}

/// Whether a read puts a space before a text that has none itself.
fn is_apart(element: &Value) -> bool {
    element["flow"]["gap"].is_u64() || element["text"].is_null()
}

/// The places [clean] hides in a text. What it kept is found again in order, and where that is not certain, more counts
/// as hidden.
fn hidden_in(text: &str, redactor: Option<&DynamicSecretRedactor>) -> Vec<Range<usize>> {
    const MASK: &str = "[REDACTED]";
    let marked = |text: &str| {
        let cleaned = clean(text, redactor, false).replace("%5BREDACTED%5D", MASK);
        cleaned.replace("data:,…", MASK)
    };
    let cleaned = marked(text);
    // The rule for addresses takes a password or a fragment out and leaves no mark.
    let parts = |s: &str| s.matches(['@', '#']).count();
    let harmless = |new: &str, old: &str| !new.contains(MASK) && parts(new) >= parts(old);
    if harmless(&cleaned, text) {
        return Vec::new();
    }
    // It also spells harmless addresses anew, which must not look like something hidden. Each is put back once.
    let (mut spelled, mut rest) = (String::new(), cleaned.as_str());
    for old in text
        .split_whitespace()
        .filter(|word| word.contains("://"))
        .take(100)
    {
        let new = marked(old);
        if harmless(&new, old)
            && let Some((before, after)) = rest.split_once(new.as_str())
        {
            spelled += &[before, old].concat();
            rest = after;
        }
    }
    let cleaned = spelled + rest;
    let kept: Vec<&str> = cleaned.split(MASK).collect();
    let (first, last) = (kept[0], kept[kept.len() - 1]);
    // Each part costs a search through the text, so a text with very many is hidden from there on.
    let middle = kept.iter().take(kept.len() - 1).skip(1).take(100);
    let same = |(a, b): &(char, char)| a == b;
    let size = |(c, _): (char, char)| c.len_utf8();
    let start = text.chars().zip(first.chars()).take_while(same);
    let mut at: usize = start.map(size).sum();
    let end = text[at..].chars().rev().zip(last.chars().rev());
    let end = text.len() - end.take_while(same).map(size).sum::<usize>();
    let mut hidden = Vec::new();
    for part in middle.filter(|part| !part.is_empty()) {
        let rest = &text[at..end];
        if let Some(found) = rest.find(part)
            && rest.rfind(part) == Some(found)
        {
            hidden.push(at..at + found);
            at += found + part.len();
        }
    }
    hidden.push(at..end);
    hidden
}

/// Texts put together, and for each byte the text and the place it comes from. Way 0 keeps the texts as they are. Rules
/// end a value at a line break or a tab, so the others make one line: 1 without space between, 2 with, 3 as shown, and
/// 4 with only the space the page has. Each text comes with the gap before it: 1 for space the page has, 2 for space
/// only the read shows, 0 for none.
fn put_together(texts: &[(&str, u64)], way: usize) -> (String, Vec<(usize, usize)>) {
    let (mut whole, mut from) = (String::new(), Vec::new());
    for (n, (text, gap)) in texts.iter().enumerate() {
        let apart = way == 2 || way == 3 && *gap > 0 || way == 4 && *gap == 1;
        if n > 0 && apart {
            whole.push(' ');
            from.push((usize::MAX, 0));
        }
        let (start, end) = (text.len() - text.trim_start().len(), text.trim_end().len());
        for (at, c) in text.char_indices() {
            if matches!(way, 1 | 2) && !(start..end).contains(&at) {
                continue;
            }
            if way == 0 || !c.is_whitespace() {
                whole.push(c);
            } else if !whole.ends_with(' ') {
                whole.push(' ');
            }
            from.resize(whole.len(), (n, at));
        }
    }
    (whole, from)
}

/// Where to search texts that were put together: from the start, and from where a text goes on in the middle of a word or
/// begins with the name of a header, to the end of the word or line. Rules find both only where one starts.
fn searches(whole: &str, from: &[(usize, usize)]) -> Vec<Range<usize>> {
    const HEADERS: [&str; 4] = ["cookie", "set-cookie", "authorization", "proxy-"];
    let in_word = |c: char| c.is_alphanumeric() || "_*.-".contains(c);
    // What follows "data:" belongs to one address.
    let goes_on = |c: char| in_word(c) || ":;,".contains(c);
    let starts = (1..whole.len()).filter_map(|at| {
        if from[at].0 == from[at - 1].0 || from[at].0 == usize::MAX {
            return None;
        }
        let after = &whole[at..whole.floor_char_boundary(at + 65_536)];
        let line = after.trim_start();
        let is_name = |name: &str| {
            line.get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        };
        let end = if HEADERS.into_iter().any(is_name) {
            line.find(['\r', '\n'])
                .map(|end| end + after.len() - line.len())
        } else if whole[..at].ends_with(goes_on) && after.starts_with(in_word) {
            // "Bearer x" and "key = x" are one secret.
            after
                .match_indices(char::is_whitespace)
                .nth(2)
                .map(|space| space.0)
        } else {
            return None;
        };
        let end = end.unwrap_or(after.len()).max(512);
        Some(at..whole.floor_char_boundary(at + end))
    });
    std::iter::once(0..whole.len()).chain(starts).collect()
}

/// Whether texts count up, as the days of a month and the links to more pages do. The digits of a card never do.
fn counts_up(texts: &[(&str, u64)]) -> bool {
    let numbers = texts.iter().map(|text| text.0.trim().parse().ok());
    let numbers: Option<Vec<u32>> = numbers.collect();
    let next = |n: &[u32]| n[0].checked_add(1) == Some(n[1]) || n[0] >= 28 && n[1] == 1;
    // Fewer digits make no card, and what else hides them is right.
    let digits: usize = texts.iter().map(|text| text.0.trim().len()).sum();
    digits >= 13 && numbers.is_some_and(|all| all.windows(2).all(next))
}

/// The texts of a read by their place in raw, masked. A page may break a card number or a key with a link, a line
/// break or a box, and a read puts the pieces next to each other again. So whatever a read puts together, and what
/// stands right inside one element, is searched as a whole too, and masked in each of its pieces.
fn masked_texts(raw: &Value, redactor: Option<&DynamicSecretRedactor>) -> HashMap<usize, String> {
    let items = raw["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let words = |at: usize| {
        let text = items[at]["text"].as_str().or(items[at]["name"].as_str());
        text.unwrap_or("")
    };
    // Bounds the work a hostile page can ask for: what is not searched any more is hidden.
    let mut left = 8_000_000_usize;
    let mut together: HashMap<_, Vec<usize>> = HashMap::new();
    for (at, item) in items.iter().enumerate() {
        let flow = &item["flow"];
        if !flow.is_object() || item["sensitive"] == true || words(at).is_empty() {
            continue;
        }
        together.insert(("", None, at as u64, None), vec![at]);
        let parts = ["block", "box", "pre", "row", "own"].into_iter();
        let parts = parts.filter_map(|part| Some((part, flow[part].as_u64()?)));
        let inside = flow["inside"].as_array().into_iter().flatten();
        let inside = inside.filter_map(|id| Some(("inside", id.as_u64()?)));
        for (part, id) in parts.chain(inside) {
            let cell = (part == "row").then(|| column_of(item));
            let place = (part, item["frameId"].as_str(), id, cell);
            together.entry(place).or_default().push(at);
        }
    }
    let mut hidden: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
    for places in together.into_values().collect::<BTreeSet<_>>() {
        let mut before = &Value::Null;
        let text = |at: &usize| {
            let item = &items[*at];
            let shown = is_apart(item) || before["text"].is_null() || !share(before, item, "block");
            before = item;
            let gap = item["flow"]["gap"].as_u64().filter(|gap| *gap == 1);
            (words(*at), gap.unwrap_or(if shown { 2 } else { 0 }))
        };
        let texts: Vec<(&str, u64)> = places.iter().map(text).collect();
        let mut searched = HashSet::new();
        for way in [0, 3, 4, 1, 2] {
            let (whole, from) = put_together(&texts, way);
            if !searched.insert(whole.clone()) {
                continue;
            }
            let mut parts = searches(&whole, &from);
            // Where all space is taken out or put in, every text would seem to go on in a word.
            parts.truncate(if matches!(way, 1 | 2) { 1 } else { parts.len() });
            let mut spans = Vec::new();
            for (n, part) in parts.into_iter().enumerate() {
                left = left.saturating_sub(if n > 0 { part.len() } else { 0 });
                if n > 0 && left == 0 {
                    spans.push(part.start..whole.len());
                    break;
                }
                let found = hidden_in(&whole[part.clone()], redactor).into_iter();
                spans.extend(found.map(|span| part.start + span.start..part.start + span.end));
            }
            for span in spans {
                let bytes = from[span].iter().filter(|(n, _)| *n != usize::MAX);
                let bytes: Vec<_> = bytes.collect();
                let ends = bytes.first().zip(bytes.last());
                if ends.is_none_or(|(first, last)| counts_up(&texts[first.0..=last.0])) {
                    continue;
                }
                for piece in bytes.chunk_by(|a, b| a.0 == b.0) {
                    let (n, last) = *piece[piece.len() - 1];
                    let end = last + texts[n].0[last..].chars().next().map_or(0, char::len_utf8);
                    hidden.entry(places[n]).or_default().push(piece[0].1..end);
                }
            }
        }
    }
    let read = (0..items.len()).filter(|at| items[*at]["flow"].is_object());
    let masked = |at: usize| {
        let mut spans = hidden.remove(&at).unwrap_or_default();
        spans.sort_by_key(|span| span.start);
        let (mut text, mut done) = (String::new(), 0);
        for span in spans.into_iter().filter(|span| !span.is_empty()) {
            if span.start >= done {
                text += &[&words(at)[done..span.start], "[REDACTED]"].concat();
            }
            done = done.max(span.end);
        }
        text += &words(at)[done..];
        let mut text = clean(&text, redactor, false);
        if items[at]["flow"]["pre"].is_null() {
            // Space that no read shows must not use up its budget.
            let mut blank = false;
            text.retain(|c| !(std::mem::replace(&mut blank, c.is_whitespace()) && blank));
        }
        (at, text)
    };
    read.map(masked).collect()
}

/// One line of a page read as text, or a whole table or code block.
struct PageRow<'a> {
    frame: &'a Value,
    body: Cow<'a, str>,
    /// What a list puts before the line.
    lead: String,
    /// The level of a heading.
    heading: Option<usize>,
    is_link: bool,
    href: Option<&'a str>,
}

fn words_of(element: &Value) -> &str {
    let words = |key: &str| element[key].as_str().filter(|text| !text.trim().is_empty());
    let name = words("name").filter(|_| element["role"] != "text");
    words("text").or(name).unwrap_or_default()
}

fn level_of(element: &Value) -> usize {
    element["level"].as_u64().unwrap_or(2).clamp(1, 6) as usize
}

fn one_spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The texts of one line in a row, each link around its own words.
fn inline_text(line: &[&Value], markdown: bool) -> String {
    let mut out = String::new();
    let mut before = (None, String::new());
    let space = |wanted: bool| if wanted { " " } else { "" };
    for run in line.chunk_by(|a, b| share(a, b, "link")) {
        let mut words = String::new();
        for element in run {
            let after = space(element["text"].is_null());
            let text = element["text"].as_str().unwrap_or(words_of(element));
            words += &[space(is_apart(element)), text, after].concat();
        }
        let link = (run[0]["href"].as_str(), one_spaced(&words));
        if link.0.is_some() && link == before {
            continue;
        }
        match link.0.filter(|_| markdown && !link.1.is_empty()) {
            Some(href) => {
                let blank = char::is_whitespace;
                let (start, end) = (
                    space(words.starts_with(blank)),
                    space(words.ends_with(blank)),
                );
                out += &format!("{start}[{}]({href}){end}", link.1);
            }
            None => out += &words,
        }
        before = link;
    }
    one_spaced(&out)
}

/// The column of a table a text is read in. What is further right goes into the last one.
fn column_of(element: &Value) -> usize {
    element["flow"]["col"].as_u64().unwrap_or(0).min(255) as usize
}

fn code_block(code: &[&Value], markdown: bool) -> String {
    let mut text = String::new();
    for (at, element) in code.iter().enumerate() {
        if at > 0 && !share(code[at - 1], element, "block") {
            text.push('\n');
        }
        text += element["text"].as_str().unwrap_or_default();
    }
    let text = text.trim_matches('\n');
    if !markdown || text.trim().is_empty() {
        return text.to_owned();
    }
    let ticks = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(ticks.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

fn table_text(cells: &[&Value], markdown: bool) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut before: Option<&Value> = None;
    let same_cell = |a: &&Value, b: &&Value| {
        share(a, b, "row") && share(a, b, "block") && a["flow"]["col"] == b["flow"]["col"]
    };
    for run in cells.chunk_by(same_cell) {
        if !before.is_some_and(|before| share(before, run[0], "row")) {
            rows.push(Vec::new());
        }
        before = Some(run[0]);
        let Some(row) = rows.last_mut() else { continue };
        let col = column_of(run[0]);
        if row.len() <= col {
            row.resize(col + 1, String::new());
        }
        row[col].push(' ');
        row[col] += &inline_text(run, markdown);
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut lines = Vec::new();
    for mut row in rows {
        row.resize(width, String::new());
        let cells = row.iter().map(|cell| one_spaced(cell));
        if !markdown {
            lines.push(cells.collect::<Vec<_>>().join("\t"));
            continue;
        }
        let cells: Vec<String> = cells.map(|cell| cell.replace('|', "\\|")).collect();
        lines.push(format!("| {} |", cells.join(" | ")));
        if lines.len() == 1 {
            lines.push(format!("|{}", " --- |".repeat(width)));
        }
    }
    lines.join("\n")
}

impl<'a> PageRow<'a> {
    /// The row an element is that says nothing about its place.
    fn of(element: &'a Value) -> Self {
        let is = |role: &str| element["role"] == role;
        Self {
            frame: &element["frameId"],
            body: Cow::Borrowed(words_of(element).trim()),
            lead: String::new(),
            heading: is("heading").then(|| level_of(element)),
            is_link: is("link"),
            href: element["href"]
                .as_str()
                .filter(|h| is("link") && !h.is_empty()),
        }
    }

    fn of_line(line: &[&'a Value], markdown: bool, items: &mut HashSet<u64>) -> Self {
        let first = line[0];
        let href = first["href"].as_str();
        // A line that is one link stays apart from its address, so that a repeated title is recognised.
        let one_link = href.is_some() && line.iter().all(|e| share(first, e, "link"));
        let depth = first["flow"]["depth"].as_u64().unwrap_or(0).min(32) as usize;
        let mut lead = "  ".repeat(depth);
        if let Some(item) = first["flow"]["item"].as_u64()
            && items.insert(item)
        {
            lead.truncate(lead.len().saturating_sub(2));
            lead += &match first["flow"]["ordinal"].as_u64() {
                Some(n) => format!("{n}. "),
                None => "- ".to_owned(),
            };
        }
        Self {
            frame: &first["frameId"],
            body: Cow::Owned(inline_text(line, markdown && !one_link)),
            lead,
            heading: first["level"].is_u64().then(|| level_of(first)),
            is_link: one_link,
            href: href.filter(|_| one_link),
        }
    }

    fn of_block(first: &'a Value, body: String) -> Self {
        let mut row = Self::of(first);
        row.body = Cow::Owned(body);
        row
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
            return self.body.clone().into_owned();
        }
        let label = match self.href {
            Some(href) => format!("[{}]({href})", self.body),
            None => self.body.clone().into_owned(),
        };
        match self.heading {
            Some(level) => format!("{}{} {label}", self.lead, "#".repeat(level)),
            None => format!("{}{label}", self.lead),
        }
    }
}

/// The rows of a read, tables and code blocks whole.
fn page_rows(elements: &[Value], markdown: bool) -> Vec<PageRow<'_>> {
    let shown = elements.iter().filter(|e| e.get("omitted").is_none());
    let elements: Vec<&Value> = shown.collect();
    let mut rows: Vec<PageRow> = Vec::new();
    let mut items = HashSet::new();
    let mut rest = elements.as_slice();
    while let Some(first) = rest.first() {
        let flow = &first["flow"];
        let mut parts = [("row", "table"), ("pre", "pre"), ("block", "block")].into_iter();
        let (part, whole) = parts.find(|part| flow[part.0].is_u64()).unzip();
        let whole = whole.unwrap_or("block");
        let same =
            |e: &&&Value| share(first, e, whole) && part.is_none_or(|p| e["flow"][p].is_u64());
        let count = rest.iter().take_while(same).count().max(1);
        let (run, after) = rest.split_at(count);
        rest = after;
        let row = match part {
            None => PageRow::of(first),
            Some("row") => PageRow::of_block(first, table_text(run, markdown)),
            Some("pre") => PageRow::of_block(first, code_block(run, markdown)),
            Some(_) => PageRow::of_line(run, markdown, &mut items),
        };
        if !row.body.trim().is_empty() && !rows.last_mut().is_some_and(|last| last.absorbs(&row)) {
            rows.push(row);
        }
    }
    rows
}

pub(crate) fn build_read_page_with_options(
    obs: &Value,
    format: &str,
    offset: usize,
    max_chars: Option<u32>,
) -> Value {
    let markdown = format == "markdown";
    let elements = obs["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let rows = page_rows(elements, markdown);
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
    // Says that the rest of the page was left out, and that a scope can ask for it.
    if obs["part"].is_string() {
        out["part"] = obs["part"].clone();
    }
    if offset > 0 || has_more {
        out["offset"] = json!(offset);
        out["hasMore"] = json!(has_more);
        if has_more {
            out["nextOffset"] = json!(next_offset);
        }
    }
    out
}
