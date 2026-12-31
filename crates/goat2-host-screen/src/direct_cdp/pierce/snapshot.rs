//! Raw CDP `DOMSnapshot.captureSnapshot` piercing for closed shadow roots in the main frame.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::origin::is_sensitive_origin;
use super::snapshot_emit::{EmitElementContext, build_element_entry, build_field_descriptor};
use super::{CLOSED_SHADOW_ID_OFFSET, MAX_CLOSED_NODES, MAX_DEPTH};
use crate::direct_cdp::redact;
use crate::direct_cdp::tab::{OpError, TabHandle};

/// Result of observing closed shadow roots in the main document via `DOMSnapshot.captureSnapshot`.
#[derive(Default)]
pub(crate) struct ClosedShadowObserveResult {
    pub(crate) elements: Vec<Value>,
    pub(crate) secrets: Vec<String>,
    pub(crate) admitted_backend_ids: Vec<u64>,
}

const CLOSED_SNAPSHOT_STYLES: &[&str] = &[
    "visibility",
    "display",
    "-webkit-text-security",
    "-webkit-user-modify",
];

fn snapshot_str(strings: &[Value], idx: Option<i64>) -> &str {
    let Some(i) = idx.and_then(|v| usize::try_from(v).ok()) else {
        return "";
    };
    strings.get(i).and_then(Value::as_str).unwrap_or("")
}

fn rare_string_map(data: &Value) -> HashMap<usize, i64> {
    let mut out = HashMap::new();
    let (Some(indices), Some(values)) = (data["index"].as_array(), data["value"].as_array()) else {
        return out;
    };
    for (idx, val) in indices.iter().zip(values.iter()) {
        if let (Some(i), Some(v)) = (
            idx.as_u64().and_then(|n| usize::try_from(n).ok()),
            val.as_i64(),
        ) {
            out.insert(i, v);
        }
    }
    out
}

fn rare_bool_set(data: &Value) -> HashSet<usize> {
    data["index"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()))
        .collect()
}

fn snapshot_attrs<'a>(
    attrs_col: Option<&Value>,
    strings: &'a [Value],
    node: usize,
) -> HashMap<String, &'a str> {
    let mut map = HashMap::new();
    let Some(list) = attrs_col
        .and_then(Value::as_array)
        .and_then(|arr| arr.get(node))
        .and_then(Value::as_array)
    else {
        return map;
    };
    let mut i = 0;
    while i + 1 < list.len() {
        let k = snapshot_str(strings, list[i].as_i64());
        let v = snapshot_str(strings, list[i + 1].as_i64());
        if !k.is_empty() {
            map.insert(k.to_ascii_lowercase(), v);
        }
        i += 2;
    }
    map
}

/// Whether the snapshot's main document holds a closed shadow root.
fn has_closed_root(snapshot: &Value) -> bool {
    let types = &snapshot["documents"][0]["nodes"]["shadowRootType"]["value"];
    let is_closed = |at: &Value| {
        let at = at.as_u64().and_then(|at| usize::try_from(at).ok());
        at.is_some_and(|at| snapshot["strings"][at] == "closed")
    };
    types
        .as_array()
        .is_some_and(|all| all.iter().any(is_closed))
}

/// Layout pixels per CSS pixel: a snapshot's boxes count the display's scale and the page's zoom. Both sizes are whole
/// pixels, so the longer one gives the closer ratio.
fn snapshot_scale(metrics: &Value) -> Option<f64> {
    let size = |of: &str, side: &str| {
        let value = metrics[of][side].as_f64();
        value.filter(|v| v.is_finite() && *v > 0.0)
    };
    let side = if size("cssContentSize", "height") >= size("cssContentSize", "width") {
        "height"
    } else {
        "width"
    };
    Some(size("contentSize", side)? / size("cssContentSize", side)?)
}

/// Parses closed shadow roots in `documents[0]` (main frame ONLY — never descending into
/// `contentDocumentIndex` or subframe documents) from a `DOMSnapshot.captureSnapshot` reply.
/// Boxes come out in CSS pixels of the viewport, like observe.js reports them; `scale` is [snapshot_scale].
/// Returns `Err(())` to fail closed on malformed snapshots, excessive depth/hosts/nodes.
pub(crate) fn parse_closed_shadow_snapshot(
    snapshot: &Value,
    page_url: &str,
    blocked_hosts: &[String],
    scale: f64,
) -> Result<ClosedShadowObserveResult, ()> {
    let strings = snapshot["strings"].as_array().ok_or(())?;
    let documents = snapshot["documents"].as_array().ok_or(())?;
    let Some(doc0) = documents.first() else {
        return Ok(ClosedShadowObserveResult::default());
    };
    let nodes = &doc0["nodes"];
    let node_types = match nodes["nodeType"].as_array() {
        Some(arr) => arr,
        None => return Ok(ClosedShadowObserveResult::default()),
    };
    let count = node_types.len();
    if count == 0 {
        return Ok(ClosedShadowObserveResult::default());
    }
    let shadow_types = rare_string_map(&nodes["shadowRootType"]);
    let has_any_closed = shadow_types
        .values()
        .any(|&idx| snapshot_str(strings, Some(idx)) == "closed");
    if !has_any_closed {
        return Ok(ClosedShadowObserveResult::default());
    }

    let parent_col = nodes["parentIndex"].as_array();
    let backend_col = nodes["backendNodeId"].as_array();
    let name_col = nodes["nodeName"].as_array();
    let value_col = nodes["nodeValue"].as_array();
    let attrs_col = nodes.get("attributes");

    let parent_of = |i: usize| -> i32 {
        parent_col
            .and_then(|a| a.get(i))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(-1)
    };
    let backend_of = |i: usize| -> Option<u64> {
        backend_col
            .and_then(|a| a.get(i))
            .and_then(Value::as_u64)
            .filter(|&id| id > 0)
    };
    let is_closed_root = |i: usize| -> bool {
        shadow_types
            .get(&i)
            .is_some_and(|&idx| snapshot_str(strings, Some(idx)) == "closed")
    };

    // Resolve `in_closed` for every node defensively (guards cycles and depth > MAX_DEPTH).
    let mut in_closed = vec![0u8; count]; // 0 = unknown, 1 = no, 2 = yes
    for i in 0..count {
        if in_closed[i] != 0 {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = i;
        let mut resolved = 1u8;
        for _ in 0..=MAX_DEPTH {
            if is_closed_root(cur) {
                resolved = 2;
                break;
            }
            if in_closed[cur] != 0 {
                resolved = in_closed[cur];
                break;
            }
            chain.push(cur);
            let p = parent_of(cur);
            if p < 0 || (p as usize) >= count {
                resolved = 1;
                break;
            }
            cur = p as usize;
            if chain.len() > MAX_DEPTH {
                return Err(());
            }
        }
        for idx in chain {
            in_closed[idx] = resolved;
        }
        if is_closed_root(i) {
            in_closed[i] = 2;
        }
    }

    let mut top_closed_roots = Vec::new();
    for i in 0..count {
        if is_closed_root(i) {
            let p = parent_of(i);
            let parent_in_closed = p >= 0 && (p as usize) < count && in_closed[p as usize] == 2;
            if !parent_in_closed {
                top_closed_roots.push(i);
            }
        }
    }
    if top_closed_roots.len() > 256 {
        return Err(());
    }

    let doc_url = snapshot_str(strings, doc0["documentURL"].as_i64());
    let fence_closed = is_sensitive_origin(page_url, blocked_hosts)
        || (!doc_url.is_empty() && is_sensitive_origin(doc_url, blocked_hosts));

    if fence_closed {
        let mut elements = Vec::new();
        for root_idx in top_closed_roots {
            let host_idx = parent_of(root_idx);
            let host_bid = (host_idx >= 0 && (host_idx as usize) < count)
                .then(|| backend_of(host_idx as usize))
                .flatten();
            let Some(raw_bid) = backend_of(root_idx).or(host_bid) else {
                continue;
            };
            elements.push(json!({
                "frameId": "main",
                "backendNodeId": CLOSED_SHADOW_ID_OFFSET.saturating_add(raw_bid),
                "parentBackendNodeId": host_bid,
                "role": "generic",
                "omitted": "closed_shadow",
            }));
        }
        return Ok(ClosedShadowObserveResult {
            elements,
            secrets: Vec::new(),
            admitted_backend_ids: Vec::new(),
        });
    }

    let input_values = rare_string_map(&nodes["inputValue"]);
    let text_values = rare_string_map(&nodes["textValue"]);
    let input_checked = rare_bool_set(&nodes["inputChecked"]);
    let option_selected = rare_bool_set(&nodes["optionSelected"]);

    let layout = &doc0["layout"];
    let mut layout_of = HashMap::new();
    if let Some(node_indices) = layout["nodeIndex"].as_array() {
        for (at, v) in node_indices.iter().enumerate() {
            if let Some(n) = v.as_u64().and_then(|n| usize::try_from(n).ok()) {
                layout_of.entry(n).or_insert(at);
            }
        }
    }
    let bounds_arr = layout["bounds"].as_array();
    let styles_arr = layout["styles"].as_array();
    let layout_text_arr = layout["text"].as_array();
    let style_at = |node: usize, style_idx: usize| -> &str {
        layout_of
            .get(&node)
            .and_then(|&at| styles_arr.and_then(|a| a.get(at)))
            .and_then(Value::as_array)
            .and_then(|row| row.get(style_idx))
            .and_then(Value::as_i64)
            .map(|s_idx| snapshot_str(strings, Some(s_idx)))
            .unwrap_or("")
    };
    let scrolled = |axis: &str| doc0[axis].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
    let (scroll_x, scroll_y) = (scrolled("scrollOffsetX"), scrolled("scrollOffsetY"));
    let bounds_at = |node: usize| -> Option<Value> {
        let at = *layout_of.get(&node)?;
        let box_arr = bounds_arr?.get(at)?.as_array()?;
        if box_arr.len() < 4 {
            return None;
        }
        let (x, y, w, h) = (
            box_arr[0].as_f64()?,
            box_arr[1].as_f64()?,
            box_arr[2].as_f64()?,
            box_arr[3].as_f64()?,
        );
        if ![x, y, w, h].iter().all(|v| v.is_finite()) {
            return None;
        }
        Some(json!({
            "x": ((x - scroll_x) / scale).round(),
            "y": ((y - scroll_y) / scale).round(),
            "width": (w / scale).round(),
            "height": (h / scale).round(),
        }))
    };
    let text_of_node = |node: usize| -> String {
        if let Some(&at) = layout_of.get(&node)
            && let Some(idx) = layout_text_arr
                .and_then(|a| a.get(at))
                .and_then(Value::as_i64)
        {
            let lt = snapshot_str(strings, Some(idx));
            if !lt.is_empty() {
                return lt.to_owned();
            }
        }
        snapshot_str(
            strings,
            value_col.and_then(|a| a.get(node)).and_then(Value::as_i64),
        )
        .to_owned()
    };

    // Pass 1: classify skipped tags, hidden subtrees, fields, and collect field/label text.
    let mut skip = vec![false; count];
    let mut hidden_subtree = vec![false; count];
    let mut is_field = vec![false; count];
    let mut field_of = vec![-1i32; count];
    let mut field_text: HashMap<usize, String> = HashMap::new();
    let mut label_of = vec![-1i32; count];
    let mut label_text: HashMap<usize, String> = HashMap::new();
    let mut id_text: HashMap<String, String> = HashMap::new();
    let mut id_of_ancestor = vec![-1i32; count];
    let mut id_attr_at: HashMap<usize, String> = HashMap::new();
    let mut label_for_map: HashMap<String, Vec<usize>> = HashMap::new();
    let mut attrs_cache: HashMap<usize, HashMap<String, &str>> = HashMap::new();
    let mut secrets: Vec<String> = Vec::new();

    for i in 0..count {
        if in_closed[i] != 2 {
            continue;
        }
        let p = parent_of(i);
        if p >= 0 && (p as usize) < count && in_closed[p as usize] == 2 {
            let pu = p as usize;
            if skip[pu] {
                skip[i] = true;
            }
            if hidden_subtree[pu] {
                hidden_subtree[i] = true;
            }
            field_of[i] = field_of[pu];
            label_of[i] = label_of[pu];
            id_of_ancestor[i] = id_of_ancestor[pu];
        }
        if skip[i] {
            continue;
        }
        let nt = node_types[i].as_u64().unwrap_or(0);
        if nt == 3 {
            let piece = text_of_node(i);
            if field_of[i] >= 0 {
                field_text
                    .entry(field_of[i] as usize)
                    .or_default()
                    .push_str(&piece);
            } else {
                if label_of[i] >= 0 {
                    let entry = label_text.entry(label_of[i] as usize).or_default();
                    if !entry.is_empty() && !piece.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(piece.trim());
                }
                if id_of_ancestor[i] >= 0
                    && let Some(id_val) = id_attr_at.get(&(id_of_ancestor[i] as usize))
                {
                    let entry = id_text.entry(id_val.clone()).or_default();
                    if !entry.is_empty() && !piece.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(piece.trim());
                }
            }
            continue;
        }
        if nt != 1 {
            continue;
        }
        let tag = snapshot_str(
            strings,
            name_col.and_then(|a| a.get(i)).and_then(Value::as_i64),
        )
        .to_ascii_uppercase();
        if matches!(
            tag.as_str(),
            "SCRIPT" | "STYLE" | "NOSCRIPT" | "TEMPLATE" | "HEAD" | "TITLE" | "META" | "LINK"
        ) {
            skip[i] = true;
            continue;
        }
        let attrs = snapshot_attrs(attrs_col, strings, i);
        let vis = style_at(i, 0);
        let disp = style_at(i, 1);
        if attrs.contains_key("hidden")
            || disp.eq_ignore_ascii_case("none")
            || vis.eq_ignore_ascii_case("hidden")
            || vis.eq_ignore_ascii_case("collapse")
        {
            hidden_subtree[i] = true;
        }
        if let Some(&id_val) = attrs.get("id").filter(|v| !v.is_empty()) {
            id_attr_at.insert(i, id_val.to_owned());
            id_of_ancestor[i] = i as i32;
        }
        if tag == "LABEL" {
            label_of[i] = i as i32;
            if let Some(&for_id) = attrs.get("for").filter(|v| !v.is_empty()) {
                label_for_map.entry(for_id.to_owned()).or_default().push(i);
            }
        }
        let input_type = attrs
            .get("type")
            .copied()
            .unwrap_or("text")
            .to_ascii_lowercase();
        let user_modify = style_at(i, 3);
        let editable = attrs.get("contenteditable").is_some_and(|&v| v != "false")
            || user_modify.starts_with("read-write");
        let is_button_input = tag == "INPUT"
            && matches!(input_type.as_str(), "button" | "submit" | "reset" | "image");
        if tag == "INPUT" && input_type == "hidden" {
            let live_val = input_values
                .get(&i)
                .map(|&idx| snapshot_str(strings, Some(idx)))
                .filter(|v| !v.is_empty())
                .or_else(|| attrs.get("value").copied())
                .unwrap_or("");
            let desc = build_field_descriptor(&attrs, Vec::new(), live_val, false);
            if redact::is_sensitive_field(&desc) && live_val.len() >= 3 {
                secrets.push(live_val.to_owned());
            }
            skip[i] = true;
            continue;
        }
        let field = tag == "TEXTAREA"
            || tag == "SELECT"
            || (tag == "INPUT" && !is_button_input)
            || editable;
        if field && field_of[i] == -1 {
            is_field[i] = true;
            field_of[i] = i as i32;
        }
        attrs_cache.insert(i, attrs);
    }

    // Pass 2: evaluate EVERY closed-shadow field (hidden or visible!) via `redact::is_sensitive_field`
    // using live snapshot values (`inputValue`, `textValue`, contenteditable text) and CSS masking.
    let mut sensitive_field = vec![false; count];
    let mut field_live_value: HashMap<usize, String> = HashMap::new();
    let mut field_label_texts: HashMap<usize, Vec<String>> = HashMap::new();
    for i in 0..count {
        if !is_field[i] {
            continue;
        }
        let tag = snapshot_str(
            strings,
            name_col.and_then(|a| a.get(i)).and_then(Value::as_i64),
        )
        .to_ascii_uppercase();
        let Some(attrs) = attrs_cache.get(&i) else {
            continue;
        };
        let editable = tag != "INPUT" && tag != "TEXTAREA" && tag != "SELECT";
        let live_val = if tag == "TEXTAREA" {
            text_values
                .get(&i)
                .map(|&idx| snapshot_str(strings, Some(idx)).to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| field_text.get(&i).cloned())
                .unwrap_or_default()
        } else if editable {
            field_text.get(&i).cloned().unwrap_or_default()
        } else if tag == "SELECT" {
            String::new()
        } else {
            input_values
                .get(&i)
                .map(|&idx| snapshot_str(strings, Some(idx)))
                .filter(|v| !v.is_empty())
                .or_else(|| attrs.get("value").copied())
                .unwrap_or("")
                .to_owned()
        };
        let mut labels = Vec::new();
        if label_of[i] >= 0
            && let Some(txt) = label_text.get(&(label_of[i] as usize))
            && !txt.trim().is_empty()
        {
            labels.push(txt.trim().to_owned());
        }
        if let Some(&id_val) = attrs.get("id")
            && let Some(lbl_indices) = label_for_map.get(id_val)
        {
            for &lbl_idx in lbl_indices {
                if let Some(txt) = label_text.get(&lbl_idx)
                    && !txt.trim().is_empty()
                {
                    labels.push(txt.trim().to_owned());
                }
            }
        }
        if let Some(&labelled_by) = attrs.get("aria-labelledby") {
            for ref_id in labelled_by.split_whitespace() {
                if let Some(txt) = id_text.get(ref_id)
                    && !txt.trim().is_empty()
                {
                    labels.push(txt.trim().to_owned());
                }
            }
        }
        let text_security = style_at(i, 2);
        let masked_by_css =
            !text_security.is_empty() && !text_security.eq_ignore_ascii_case("none");
        let desc = build_field_descriptor(attrs, labels.clone(), &live_val, masked_by_css);
        if redact::is_sensitive_field(&desc) {
            sensitive_field[i] = true;
            if live_val.len() >= 3 {
                secrets.push(live_val.clone());
            }
        }
        field_live_value.insert(i, live_val);
        field_label_texts.insert(i, labels);
    }

    // Pass 3: emit visible closed-shadow elements (deduplicated, offset-applied).
    let mut elements = Vec::new();
    let mut admitted_backend_ids = Vec::new();
    let mut seen_bids = HashSet::new();
    let mut emitted_total = 0usize;

    let map_parent_bid = |node: usize| -> Option<u64> {
        let p = parent_of(node);
        if p < 0 || (p as usize) >= count {
            return None;
        }
        let pu = p as usize;
        let bid = backend_of(pu)?;
        Some(if in_closed[pu] == 2 {
            CLOSED_SHADOW_ID_OFFSET.saturating_add(bid)
        } else {
            bid
        })
    };

    for i in 0..count {
        if in_closed[i] != 2 || skip[i] || hidden_subtree[i] || !layout_of.contains_key(&i) {
            continue;
        }
        let Some(raw_bid) = backend_of(i) else {
            continue;
        };
        if !seen_bids.insert(raw_bid) {
            continue;
        }
        let nt = node_types[i].as_u64().unwrap_or(0);
        let offset_bid = CLOSED_SHADOW_ID_OFFSET.saturating_add(raw_bid);
        let parent_bid = map_parent_bid(i);
        let mut entry = if nt == 3 {
            if field_of[i] >= 0 {
                continue;
            }
            let raw_text = text_of_node(i);
            let trimmed = raw_text.split_whitespace().collect::<Vec<_>>().join(" ");
            if trimmed.is_empty() {
                continue;
            }
            json!({
                "frameId": "main",
                "backendNodeId": offset_bid,
                "parentBackendNodeId": parent_bid,
                "role": "text",
                "text": trimmed,
            })
        } else if nt == 1 {
            let Some(attrs) = attrs_cache.get(&i) else {
                continue;
            };
            let tag = snapshot_str(
                strings,
                name_col.and_then(|a| a.get(i)).and_then(Value::as_i64),
            )
            .to_ascii_uppercase();
            let Some(built) = build_element_entry(&EmitElementContext {
                node: i,
                tag: tag.as_str(),
                attrs,
                user_modify: style_at(i, 3),
                offset_bid,
                parent_bid,
                is_field: is_field[i],
                field_of: field_of[i],
                sensitive: sensitive_field[i],
                input_checked: &input_checked,
                option_selected: &option_selected,
                field_live_value: &field_live_value,
                field_label_texts: &field_label_texts,
            }) else {
                continue;
            };
            built
        } else {
            continue;
        };

        emitted_total += 1;
        if emitted_total > MAX_CLOSED_NODES {
            return Err(());
        }
        if let Some(bounds) = bounds_at(i) {
            entry["bounds"] = bounds;
        }
        elements.push(entry);
        admitted_backend_ids.push(raw_bid);
    }

    Ok(ClosedShadowObserveResult {
        elements,
        secrets,
        admitted_backend_ids,
    })
}

const SNAPSHOT_ARGS: fn() -> Value =
    || json!({"computedStyles": CLOSED_SNAPSHOT_STYLES, "includeDOMRects": true});

/// Every hidden word is looked for in every text. All frames together stay near what the page itself may have.
const MAX_FRAME_WORDS: usize = 64;

/// The documents the page script reads from one frame, or from the page: its own and those of the frames inside it, except
/// of another site. Those are read on their own. Frames that share a document.domain have the end of their host in common.
fn documents_of<'a>(snapshot: &'a Value, frame: Option<&str>) -> Option<Vec<&'a Value>> {
    let strings = snapshot["strings"].as_array()?;
    let all = snapshot["documents"].as_array()?;
    if all.is_empty() && frame.is_none() {
        return Some(Vec::new());
    }
    let site = |document: &Value| {
        let url = url::Url::parse(snapshot_str(strings, document["documentURL"].as_i64())).ok()?;
        let mut end: Vec<String> = url.host_str()?.rsplit('.').map(str::to_owned).collect();
        end.truncate(2);
        Some(end)
    };
    let own = all.iter().position(|document| {
        frame.is_none_or(|id| snapshot_str(strings, document["frameId"].as_i64()) == id)
    })?;
    let home = site(&all[own]);
    let (mut found, mut seen) = (vec![own], HashSet::from([own]));
    let mut at = 0;
    while let Some(document) = found.get(at).map(|index| &all[*index]) {
        at += 1;
        // An index past the end is a document of another process, which is read on its own too.
        let inner = rare_string_map(&document["nodes"]["contentDocumentIndex"]).into_values();
        let inner = inner.filter_map(|index| usize::try_from(index).ok());
        for inner in inner.filter(|index| *index < all.len()) {
            let other = home.is_some() && site(&all[inner]).is_some_and(|s| Some(s) != home);
            if !other && seen.insert(inner) {
                found.push(inner);
            }
        }
    }
    Some(found.into_iter().map(|index| &all[index]).collect())
}

/// The words in the slots of closed roots that show as dots. The page script finds them right in the host and cannot see
/// the slot. A snapshot lists a slotted text under its slot. None when there are too many to look for.
fn dotted_in_closed_slots(snapshot: &Value, frame: Option<&str>) -> Option<HashSet<String>> {
    let most = frame.map_or(MAX_CLOSED_NODES, |_| MAX_FRAME_WORDS);
    let strings = snapshot["strings"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let is_dots = |text: &str| {
        text.chars()
            .all(|c| "•●◦■∙".contains(c) || c.is_whitespace())
    };
    let index = |value: &Value| value.as_u64().and_then(|at| usize::try_from(at).ok());
    let mut words = HashSet::new();
    for document in documents_of(snapshot, frame)? {
        let (nodes, layout) = (&document["nodes"], &document["layout"]);
        let mut closed = rare_string_map(&nodes["shadowRootType"]);
        closed.retain(|_, kind| snapshot_str(strings, Some(*kind)) == "closed");
        if closed.is_empty() {
            continue;
        }
        let boxes = layout["nodeIndex"].as_array().into_iter().flatten();
        for (at, node) in boxes.enumerate() {
            let Some(node) = index(node).filter(|node| nodes["nodeType"][*node] == 3) else {
                continue;
            };
            let text = snapshot_str(strings, nodes["nodeValue"][node].as_i64()).trim();
            let shown = snapshot_str(strings, layout["text"][at].as_i64()).trim();
            if shown.is_empty() || !is_dots(shown) || is_dots(text) {
                continue;
            }
            let parent = |node: &usize| index(&nodes["parentIndex"][*node]);
            let slot = parent(&node)
                .filter(|slot| snapshot_str(strings, nodes["nodeName"][*slot].as_i64()) == "SLOT");
            let mut around = std::iter::successors(slot, parent).take(MAX_DEPTH);
            if around.any(|node| closed.contains_key(&node)) {
                words.insert(text.to_owned());
                if words.len() > most {
                    return None;
                }
            }
        }
    }
    Some(words)
}

/// [dotted_in_closed_slots] of the document as it is now, or None when it cannot be read.
pub(crate) async fn closed_slot_secrets(handle: &TabHandle) -> Option<HashSet<String>> {
    let snapshot = handle.cdp("DOMSnapshot.captureSnapshot", SNAPSHOT_ARGS());
    let frame = handle.frame.as_ref().map(|scope| scope.frame_id.as_str());
    dotted_in_closed_slots(&snapshot.await.ok()?, frame)
}

/// Raw CDP closed shadow DOM observation for `direct_cdp` via `DOMSnapshot.captureSnapshot`:
/// - Reads main frame document (`documents[0]`) ONLY (never pierces same-process iframes).
/// - On sensitive/fenced/blocked/opaque origins: emits one `omitted: "closed_shadow"` per closed
///   host with `CLOSED_SHADOW_ID_OFFSET` applied, leaking nothing.
/// - On non-sensitive origins: pierces closed shadow trees with live snapshot values, computed
///   visibility/CSS-masking, full `redact::is_sensitive_field` checking, and fail-closed limits.
pub(crate) async fn closed_shadow_observe_elements(
    handle: &TabHandle,
    url: &str,
) -> Result<ClosedShadowObserveResult, OpError> {
    let snapshot = handle
        .cdp("DOMSnapshot.captureSnapshot", SNAPSHOT_ARGS())
        .await?;
    let dotted = dotted_in_closed_slots(&snapshot, None).ok_or(OpError::Failed)?;
    if !has_closed_root(&snapshot) {
        return Ok(ClosedShadowObserveResult {
            secrets: dotted.into_iter().collect(),
            ..Default::default()
        });
    }
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await?;
    let scale = snapshot_scale(&metrics).ok_or(OpError::Failed)?;
    let policy = (handle.browser.policy)();
    let closed = parse_closed_shadow_snapshot(&snapshot, url, &policy.blocked_hosts, scale);
    let mut closed = closed.map_err(|()| OpError::Failed)?;
    closed.secrets.extend(dotted);
    Ok(closed)
}
