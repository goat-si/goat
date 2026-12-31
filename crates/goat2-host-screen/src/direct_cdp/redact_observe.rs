//! Observation finalization, limits enforcement, cross-frame split-fragment redaction,
//! exact numeric field value preservation, and read-page formatting split from `redact.rs`.

#[path = "redact_observe/pieces.rs"]
mod pieces;

use super::{ROLES, is_sensitive_subframe_url, redact_observed_with, redact_url_with};
use crate::direct_cdp::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use crate::direct_cdp::sensitive_redaction::redact_cross_frame_fragments;
use serde::Serialize;
use serde_json::{Value, json};
use std::borrow::Cow;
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
            let mut apart = false;
            elements.retain_mut(|el| {
                let kept = keep(el);
                // What stood around a text that goes must not be read as one word.
                if kept
                    && std::mem::take(&mut apart)
                    && el["flow"].is_object()
                    && let Some(text) = el["text"].as_str()
                {
                    el["text"] = json!([" ", text].concat());
                }
                apart |= !kept;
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
        let kept = observation["elements"].as_array().filter(|_| extra > 0);
        let kept = kept.map(|all| most_useful(all, limits.max_elements));
        let mut at = 0;
        Self::retain(observation, |_| {
            at += 1;
            kept.as_ref().is_none_or(|kept| kept.contains(&(at - 1)))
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
                let flow = element.get("flow").unwrap_or(&Value::Null);
                let link = (flow["link"].as_u64(), flow["block"].as_u64());
                // Every text of a link has its address, which a read writes once in a line.
                let counted = link.0.is_some() && Some(link) == last_link;
                last_link = Some(link);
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
        if let Some(elements) = observation["elements"].as_array_mut() {
            fit_options(elements, budget.min(MAX_OPTIONS_TEXT));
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

/// The places of the elements to keep when not all of them fit: what can be used in view, then what else is in view, then
/// the rest, each in the order of the page. A read keeps its order alone. Runs on what is delivered, so the choice tells
/// nothing about a hidden text.
fn most_useful(all: &[Value], most: usize) -> HashSet<usize> {
    let rank = |element: &Value| {
        let states = element["states"].as_array();
        if element["flow"].is_object() {
            0
        } else if states.is_some_and(|all| all.iter().any(|state| state == "offscreen")) {
            2
        } else {
            u8::from(!crate::direct_cdp::ops::is_interactive_element(element))
        }
    };
    let mut places: Vec<usize> = (0..all.len()).collect();
    places.sort_by_key(|at| rank(&all[*at]));
    places.into_iter().take(most).collect()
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

/// The page script puts this around each short text of a name, which joins its texts without a space (observe_names.js).
const MARK: char = '\u{fdd0}';

impl ObserveLimits {
    /// Hides each short text that is a secret by itself and takes the marks out. Joined to others it would not be found: a code
    /// with each digit in a slot of its own reads whole in its heading.
    pub(crate) fn keep_short_texts_apart(raw: &mut Value, secrets: &mut DynamicSecrets) {
        let values = &mut secrets.sensitive_values;
        let unmarked = values.iter().filter(|value| value.contains(MARK));
        let unmarked: Vec<String> = unmarked.map(|value| value.replace(MARK, "")).collect();
        values.extend(unmarked);
        let short = values.iter().map(|value| one_spaced(value));
        let short: HashSet<String> = short.filter(|value| value.len() < 4).collect();
        let judge = |text: &mut Value| {
            let Some(marked) = text.as_str().filter(|text| text.contains(MARK)) else {
                return;
            };
            let mut joined = String::with_capacity(marked.len());
            for part in marked.split(MARK) {
                if !part.is_empty() && short.contains(part.trim()) {
                    joined.push('•');
                } else {
                    joined.push_str(part);
                }
            }
            *text = json!(joined);
        };
        for element in raw["elements"].as_array_mut().into_iter().flatten() {
            for key in ["name", "text"] {
                element.get_mut(key).map(judge);
            }
            for key in ["selected", "options"] {
                let labels = element
                    .get_mut("field")
                    .and_then(|field| field.get_mut(key));
                for label in labels.and_then(Value::as_array_mut).into_iter().flatten() {
                    judge(if label.is_object() {
                        &mut label["label"]
                    } else {
                        label
                    });
                }
            }
        }
    }
}

const MAX_OPTIONS: usize = 50;
const MAX_OPTION_CHARS: usize = 100;
const MAX_OPTIONS_TEXT: usize = 20_000;

/// Keeps the options that fit in this many bytes and counts the others.
fn fit_options(elements: &mut [Value], mut left: usize) {
    for element in elements {
        let Some(field) = element.get_mut("field").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(Value::Array(mut options)) = field.remove("options") else {
            continue;
        };
        let listed = options.len();
        options.retain(|option| {
            let size = option["label"].as_str().map_or(0, str::len) + 10;
            let fits = size <= left;
            left = if fits { left - size } else { 0 };
            fits
        });
        if options.len() < listed {
            let more = field.get("moreOptions").and_then(Value::as_u64);
            let more = more.unwrap_or(0) + (listed - options.len()) as u64;
            field.insert("moreOptions".into(), json!(more));
        }
        if !options.is_empty() {
            field.insert("options".into(), json!(options));
        }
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
    // Bounds the work. What is delivered is cut after the filters.
    let mut options_left = 10 * MAX_OPTIONS_TEXT;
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
    let (masked_texts, spent) = pieces::masked_texts(raw, redactor);
    truncated |= spent;
    // The page sends the address of a link once.
    let link_of = |e: &Value| {
        Some((
            e["frameId"].as_str()?.to_owned(),
            e["flow"]["link"].as_u64()?,
        ))
    };
    let mut addresses = HashMap::new();
    for e in items {
        if let (Some(link), Some(href)) = (link_of(e), e["href"].as_str()) {
            let cleaned = || clean(href, redactor, true);
            addresses.entry(link).or_insert_with(cleaned);
        }
    }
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
            let address = link_of(e).and_then(|link| addresses.get(&link));
            let s = match address.filter(|_| is_url) {
                Some(address) => Some(address.clone()),
                None => {
                    let s = masked.map(String::as_str).or_else(|| e[key].as_str());
                    s.map(|s| clean(s, redactor, is_url))
                }
            };
            if let Some(s) = s {
                let s = clamp(s, cap, &mut budget, &mut truncated);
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
            if let Some(options) = f.get("options").and_then(Value::as_array) {
                let listed = options.iter().take(MAX_OPTIONS);
                let labels = listed.clone().filter_map(|option| option["label"].as_str());
                let size: usize = labels.clone().map(|label| label.len() + 10).sum();
                let fits = size <= options_left;
                options_left = if fits { options_left - size } else { 0 };
                // Which labels of a list are hidden would tell what the secret is: "07" of the hours.
                let hides = !fits
                    || labels.clone().any(|label| {
                        let cleaned = clean(label, redactor, false);
                        // Cleaning also completes a bare address: https://example.com/.
                        cleaned != label && cleaned.strip_suffix('/') != Some(label)
                    });
                let mut more = f.get("moreOptions").and_then(Value::as_u64).unwrap_or(0);
                if hides {
                    more += options.len() as u64;
                } else {
                    let listed = listed.zip(labels).map(|(option, label)| {
                        let (mut room, mut cut) = (MAX_OPTION_CHARS, false);
                        let label = clamp(label.to_owned(), MAX_OPTION_CHARS, &mut room, &mut cut);
                        let mut listed = json!({"index": option["index"].as_u64(), "label": label});
                        if option["disabled"] == true {
                            listed["disabled"] = json!(true);
                        }
                        listed
                    });
                    field.insert("options".into(), listed.collect());
                }
                if more > 0 {
                    field.insert("moreOptions".into(), json!(more));
                }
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
    unname_masked_cards(raw, &mut elements);
    let total: usize = reasons.values().fold(0usize, |a, b| a.saturating_add(*b));
    let reference = json!({"threadId":clean(raw["ref"]["threadId"].as_str().unwrap_or(""), redactor, false).chars().take(256).collect::<String>(),"tabId":clean(raw["ref"]["tabId"].as_str().unwrap_or(""), redactor, false).chars().take(256).collect::<String>(),"generation":raw["ref"]["generation"].as_u64().unwrap_or(0)});
    let mut result = json!({"version":1,"ref":reference,"surfaceGeneration":raw["surfaceGeneration"].as_u64().unwrap_or(0),"url":url,"title":title,"frames":frames,"elements":elements,"truncated":truncated,"omitted":{"total":total,"byReason":reasons},"limits":limits});
    if let Some(scrolled) = raw["scrolled"].as_object() {
        let numbers = scrolled.iter().filter(|(_, at)| at.is_number());
        result["scrolled"] = numbers
            .map(|(axis, at)| (axis.clone(), at.clone()))
            .collect();
    }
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

/// Takes the name off every card that holds a masked text. The name repeats the texts in the card with spaces between them,
/// where a secret that is split over them, or over the card and what stands beside it, is not found.
fn unname_masked_cards(raw: &Value, elements: &mut [Value]) {
    let id = |element: &Value| element["backendNodeId"].as_u64();
    let all = raw["elements"].as_array().into_iter().flatten();
    let mut cards: HashSet<u64> = all
        .filter(|element| element["isCard"] == true)
        .filter_map(id)
        .collect();
    if cards.is_empty() {
        return;
    }
    let up = |element: &Value| Some((id(element)?, element["parentBackendNodeId"].as_u64()?));
    let parents: HashMap<u64, u64> = elements.iter().filter_map(up).collect();
    let mut masked = HashSet::new();
    for element in elements.iter() {
        let words = [&element["name"], &element["text"]];
        let mut words = words.into_iter().filter_map(Value::as_str);
        if words.any(|words| words.contains("[REDACTED]")) {
            let mut at = id(element);
            while let Some(node) = at.filter(|node| masked.insert(*node)) {
                at = parents.get(&node).copied();
            }
        }
    }
    cards.retain(|card| masked.contains(card));
    for element in elements {
        if id(element).is_some_and(|id| cards.contains(&id)) {
            element["name"] = json!("[REDACTED]");
        }
    }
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
            out.push(' ');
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
