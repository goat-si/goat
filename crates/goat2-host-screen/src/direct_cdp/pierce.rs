//! What only the browser's own DOM shows: closed shadow roots and CSS generated content.
//!
//! `DOM.getDocument {depth: -1, pierce: true}` returns every node, closed shadow roots and
//! same-process frame documents included; page scripts and the isolated world cannot see inside a
//! closed root. Screenshots mask each closed root's host box; pdf checks every string, generated
//! content included, before it prints.

use super::scripts::{RedactionOpaque, RedactionRect};
use super::tab::{OpError, TabHandle};
use super::transport::CdpError;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;

/// Pages deeper or larger than this are not checked (callers refuse).
const MAX_DEPTH: usize = 512;
/// Most pseudo-elements whose generated content pdf reads before it refuses instead.
pub(crate) const MAX_PSEUDO: usize = 2_000;

/// The pierced document of the tab's main frame.
pub(crate) async fn document(handle: &TabHandle) -> Result<Value, OpError> {
    let document = handle
        .cdp("DOM.getDocument", json!({"depth": -1, "pierce": true}))
        .await?;
    Ok(document["root"].clone())
}

/// Walks every node (children, shadow roots, frame documents, template content, pseudo-elements);
/// false when the tree is deeper than [MAX_DEPTH].
pub(crate) fn walk(node: &Value, depth: usize, visit: &mut dyn FnMut(&Value) -> bool) -> bool {
    if depth > MAX_DEPTH || !visit(node) {
        return false;
    }
    parts(node).all(|child| walk(child, depth + 1, visit))
}

fn parts(node: &Value) -> impl Iterator<Item = &Value> {
    ["children", "shadowRoots", "pseudoElements"]
        .into_iter()
        .filter_map(|key| node[key].as_array())
        .flatten()
        .chain(node.get("contentDocument"))
        .chain(node.get("templateContent"))
}

/// The browser's answer to DOM.getContentQuads for a node without layout (it paints nothing).
pub(crate) const NO_LAYOUT: &str = "Could not compute content quads.";

/// Whether a failed quad read proves the node paints nothing: only the browser's own "no layout"
/// answer does; every other failure (closed connection, timeout, another refusal) refuses the shot.
pub(crate) fn paints_nothing(error: &CdpError) -> bool {
    matches!(error, CdpError::Protocol { message, .. } if message == NO_LAYOUT)
}

/// Most nodes inside closed shadow roots a screenshot masks one by one before it refuses instead.
pub(crate) const MAX_CLOSED_NODES: usize = 2_000;

/// Backend ids of every node that can paint for a closed shadow root: each host, and every element
/// and text node inside a closed root (nested roots and frames included). None past
/// [MAX_CLOSED_NODES] or when the tree is too deep.
pub(crate) fn closed_root_nodes(root: &Value, frames_only: bool) -> Option<Vec<u64>> {
    let wanted = |node: &Value| {
        !frames_only
            || matches!(
                node["nodeName"].as_str(),
                Some("IFRAME" | "FRAME" | "EMBED" | "OBJECT")
            )
    };
    let mut ids = Vec::new();
    let mut ok = true;
    let complete = walk(root, 0, &mut |node| {
        for shadow in node["shadowRoots"].as_array().into_iter().flatten() {
            if shadow["shadowRootType"] != "closed" {
                continue;
            }
            ids.extend(node["backendNodeId"].as_u64().filter(|_| wanted(node)));
            ok &= walk(shadow, 0, &mut |inner| {
                if matches!(inner["nodeType"].as_u64(), Some(1 | 3)) && wanted(inner) {
                    ids.extend(inner["backendNodeId"].as_u64());
                }
                ids.len() <= MAX_CLOSED_NODES
            });
        }
        ok && ids.len() <= MAX_CLOSED_NODES
    });
    (complete && ok).then(|| {
        ids.sort_unstable();
        ids.dedup();
        ids
    })
}

/// The same hosts as the desktop's sensitiveOriginHosts.ts (a test compares them).
const SENSITIVE_HOST_SUFFIXES: &[&str] = &[
    "accounts.google.com",
    "login.microsoftonline.com",
    "login.live.com",
    "appleid.apple.com",
    "idmsa.apple.com",
    "auth0.com",
    "okta.com",
    "oktapreview.com",
    "onelogin.com",
    "duo.com",
    "duosecurity.com",
    "nid.naver.com",
    "accounts.kakao.com",
    "kauth.kakao.com",
    "stripe.com",
    "stripe.network",
    "paypal.com",
    "braintreegateway.com",
    "adyen.com",
    "checkout.com",
    "square.com",
    "squareup.com",
    "cardinalcommerce.com",
    "pay.google.com",
    "tosspayments.com",
    "inicis.com",
    "kginicis.com",
    "nicepay.co.kr",
    "kcp.co.kr",
    "danal.co.kr",
    "kakaopay.com",
    "pay.kakao.com",
    "pay.naver.com",
    "payco.com",
    "iamport.kr",
    "portone.io",
    "1password.com",
    "bitwarden.com",
    "lastpass.com",
    "dashlane.com",
    "keepersecurity.com",
    "nordpass.com",
    "roboform.com",
    "enpass.io",
    "recaptcha.net",
    "hcaptcha.com",
    "challenges.cloudflare.com",
    "arkoselabs.com",
    "funcaptcha.com",
    "niceid.co.kr",
    "kmcert.com",
    "sci.co.kr",
    "passauth.co.kr",
];

pub(crate) fn is_sensitive_origin(url_str: &str, blocked_hosts: &[String]) -> bool {
    let Ok(parsed) = url::Url::parse(url_str) else {
        return true;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return true;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return true;
    }
    let Some(raw_host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return true;
    };
    let host = raw_host.trim_end_matches('.');
    if host.is_empty() {
        return true;
    }
    if goat2_contracts::blocked_browser_hosts::url_is_blocked(url_str, blocked_hosts) {
        return true;
    }
    if goat2_host_secrets::blocked_hosts::is_blocked_host(host).is_some() {
        return true;
    }
    if super::redact::has_sensitive_host_label(host) {
        return true;
    }
    SENSITIVE_HOST_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

/// Offset applied to Raw CDP backendNodeIds returned for pierced closed-shadow elements so they
/// never collide with `observe.js`'s synthetic isolated-world element registry ids (1, 2, 3, ...).
pub(crate) const CLOSED_SHADOW_ID_OFFSET: u64 = 1_000_000_000;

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

fn rare_string_map(data: &Value) -> std::collections::HashMap<usize, i64> {
    let mut out = std::collections::HashMap::new();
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

fn rare_bool_set(data: &Value) -> std::collections::HashSet<usize> {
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
) -> std::collections::HashMap<String, &'a str> {
    let mut map = std::collections::HashMap::new();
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

fn closed_snapshot_states(
    attrs: &std::collections::HashMap<String, &str>,
    is_checked: bool,
    is_selected: bool,
) -> Vec<&'static str> {
    let mut states = Vec::new();
    if attrs.contains_key("disabled") || attrs.get("aria-disabled").copied() == Some("true") {
        states.push("disabled");
    }
    if is_checked
        || attrs.contains_key("checked")
        || attrs.get("aria-checked").copied() == Some("true")
    {
        states.push("checked");
    }
    if attrs.get("aria-checked").copied() == Some("mixed")
        || attrs.get("aria-pressed").copied() == Some("mixed")
    {
        states.push("mixed");
    }
    match attrs.get("aria-expanded").copied() {
        Some("true") => states.push("expanded"),
        Some("false") => states.push("collapsed"),
        _ => {}
    }
    if attrs.get("aria-pressed").copied() == Some("true") {
        states.push("pressed");
    }
    if is_selected || attrs.get("aria-selected").copied() == Some("true") {
        states.push("selected");
    }
    if attrs.contains_key("readonly") || attrs.get("aria-readonly").copied() == Some("true") {
        states.push("readonly");
    }
    if attrs.contains_key("required") || attrs.get("aria-required").copied() == Some("true") {
        states.push("required");
    }
    if attrs
        .get("aria-invalid")
        .copied()
        .is_some_and(|v| !v.is_empty() && v != "false")
    {
        states.push("invalid");
    }
    if attrs.get("aria-modal").copied() == Some("true") {
        states.push("modal");
    }
    states
}

/// The role part of an observe query. Its name and text are matched once secrets are masked (ops.rs): an answer that
/// depends on raw page text would tell whether a masked value holds the guess.
fn matches_observe_role(entry: &Value, query: Option<&Value>) -> bool {
    let wanted = query.and_then(|q| q["role"].as_str()).unwrap_or("").trim();
    let role = entry["role"].as_str().unwrap_or("");
    role.to_ascii_lowercase()
        .contains(&wanted.to_ascii_lowercase())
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
    query: Option<&Value>,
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
    let mut layout_of = std::collections::HashMap::new();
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
    let mut field_text: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    let mut label_of = vec![-1i32; count];
    let mut label_text: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    let mut id_text: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut id_of_ancestor = vec![-1i32; count];
    let mut id_attr_at: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    let mut label_for_map: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    let mut attrs_cache: std::collections::HashMap<usize, std::collections::HashMap<String, &str>> =
        std::collections::HashMap::new();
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
            let desc = super::redact::FieldDescriptor {
                type_: attrs.get("type").map(|s| (*s).to_owned()),
                autocomplete: attrs.get("autocomplete").map(|s| (*s).to_owned()),
                name: attrs.get("name").map(|s| (*s).to_owned()),
                id: attrs.get("id").map(|s| (*s).to_owned()),
                aria_label: attrs.get("aria-label").map(|s| (*s).to_owned()),
                placeholder: attrs.get("placeholder").map(|s| (*s).to_owned()),
                title: attrs.get("title").map(|s| (*s).to_owned()),
                label_texts: Vec::new(),
                value: (!live_val.is_empty()).then(|| live_val.to_owned()),
                masked_by_css: false,
            };
            if super::redact::is_sensitive_field(&desc) && live_val.len() >= 3 {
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
    let mut field_live_value: std::collections::HashMap<usize, String> =
        std::collections::HashMap::new();
    let mut field_label_texts: std::collections::HashMap<usize, Vec<String>> =
        std::collections::HashMap::new();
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
        let desc = super::redact::FieldDescriptor {
            type_: attrs.get("type").map(|s| (*s).to_owned()),
            autocomplete: attrs.get("autocomplete").map(|s| (*s).to_owned()),
            name: attrs.get("name").map(|s| (*s).to_owned()),
            id: attrs.get("id").map(|s| (*s).to_owned()),
            aria_label: attrs.get("aria-label").map(|s| (*s).to_owned()),
            placeholder: attrs.get("placeholder").map(|s| (*s).to_owned()),
            title: attrs.get("title").map(|s| (*s).to_owned()),
            label_texts: labels.clone(),
            value: (!live_val.is_empty()).then(|| live_val.clone()),
            masked_by_css,
        };
        if super::redact::is_sensitive_field(&desc) {
            sensitive_field[i] = true;
            if live_val.len() >= 3 {
                secrets.push(live_val.clone());
            }
        }
        field_live_value.insert(i, live_val);
        field_label_texts.insert(i, labels);
    }

    // Pass 3: emit visible closed-shadow elements (deduplicated, offset-applied, of the query's role).
    let mut elements = Vec::new();
    let mut admitted_backend_ids = Vec::new();
    let mut seen_bids = std::collections::HashSet::new();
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
            let explicit_role = attrs
                .get("role")
                .and_then(|r| r.split_whitespace().next())
                .map(str::to_ascii_lowercase);
            let role = explicit_role.unwrap_or_else(|| match tag.as_str() {
                "BUTTON" => "button".to_owned(),
                "A" if attrs.contains_key("href") => "link".to_owned(),
                "TEXTAREA" => "textbox".to_owned(),
                "SELECT" => "combobox".to_owned(),
                "INPUT" if is_button_input => "button".to_owned(),
                "INPUT" if input_type == "checkbox" => "checkbox".to_owned(),
                "INPUT" if input_type == "radio" => "radio".to_owned(),
                "INPUT" if input_type == "search" => "searchbox".to_owned(),
                "INPUT" if input_type == "number" => "spinbutton".to_owned(),
                "INPUT" if input_type == "range" => "slider".to_owned(),
                "INPUT" if input_type == "file" => "button".to_owned(),
                "INPUT" => "textbox".to_owned(),
                "IMG" => "img".to_owned(),
                "CANVAS" => "canvas".to_owned(),
                "DIALOG" => "dialog".to_owned(),
                t if t.len() == 2
                    && t.starts_with('H')
                    && matches!(t.as_bytes()[1], b'1'..=b'6') =>
                {
                    "heading".to_owned()
                }
                _ if editable => "textbox".to_owned(),
                _ => "generic".to_owned(),
            });
            let checked = input_checked.contains(&i)
                || attrs.contains_key("checked")
                || attrs.get("aria-checked").copied() == Some("true");
            let selected = option_selected.contains(&i);
            let states = closed_snapshot_states(attrs, checked, selected);

            if is_field[i] {
                let val = field_live_value.get(&i).map(String::as_str).unwrap_or("");
                let kind = if editable && tag != "INPUT" {
                    "contenteditable"
                } else if tag == "TEXTAREA" {
                    "textarea"
                } else if tag == "SELECT" {
                    "select"
                } else {
                    match input_type.as_str() {
                        "text" | "password" | "email" | "number" | "tel" | "url" | "search"
                        | "date" | "checkbox" | "radio" | "range" | "file" => input_type.as_str(),
                        _ => "other",
                    }
                };
                let mut e = json!({
                    "frameId": "main",
                    "backendNodeId": offset_bid,
                    "parentBackendNodeId": parent_bid,
                    "role": role,
                    "field": {
                        "kind": kind,
                        "filled": if matches!(kind, "checkbox" | "radio") { checked } else { !val.is_empty() },
                    }
                });
                if matches!(kind, "checkbox" | "radio") {
                    e["field"]["checked"] = json!(checked);
                }
                if attrs.contains_key("required")
                    || attrs.get("aria-required").copied() == Some("true")
                {
                    e["field"]["required"] = json!(true);
                }
                if sensitive_field[i] {
                    e["sensitive"] = json!(true);
                } else if let Some(label) = attrs
                    .get("aria-label")
                    .copied()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::trim)
                    .map(str::to_owned)
                    .or_else(|| field_label_texts.get(&i).and_then(|v| v.first()).cloned())
                    .or_else(|| {
                        attrs
                            .get("placeholder")
                            .or_else(|| attrs.get("title"))
                            .copied()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| s.trim().to_owned())
                    })
                {
                    e["name"] = json!(label);
                }
                if !states.is_empty() {
                    e["states"] = json!(states);
                }
                e
            } else if field_of[i] == -1 && role != "generic" {
                let mut e = json!({
                    "frameId": "main",
                    "backendNodeId": offset_bid,
                    "parentBackendNodeId": parent_bid,
                    "role": role,
                });
                if let Some(label) = attrs
                    .get("aria-label")
                    .or_else(|| attrs.get("alt"))
                    .or_else(|| attrs.get("title"))
                    .copied()
                    .filter(|s| !s.trim().is_empty())
                {
                    e["name"] = json!(label.trim());
                }
                if tag == "A"
                    && let Some(&href) = attrs.get("href")
                {
                    e["href"] = json!(href);
                }
                if tag.len() == 2
                    && tag.starts_with('H')
                    && let Some(lvl) = tag.as_bytes()[1].checked_sub(b'0')
                    && (1..=6).contains(&lvl)
                {
                    e["level"] = json!(lvl);
                }
                if !states.is_empty() {
                    e["states"] = json!(states);
                }
                e
            } else {
                continue;
            }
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
        if matches_observe_role(&entry, query) {
            elements.push(entry);
            admitted_backend_ids.push(raw_bid);
        }
    }

    Ok(ClosedShadowObserveResult {
        elements,
        secrets,
        admitted_backend_ids,
    })
}

/// Metadata inspected via Raw CDP `DOM.describeNode` before mutating a closed-shadow node.
#[derive(Debug, Clone)]
pub(crate) struct ClosedNodeMeta {
    pub(crate) tag_name: String,
    pub(crate) input_type: String,
    pub(crate) disabled: bool,
    pub(crate) readonly: bool,
    pub(crate) multiple: bool,
    /// A file input that takes one directory and no files.
    pub(crate) webkitdirectory: bool,
    pub(crate) contenteditable: bool,
}

/// Inspects a closed-shadow node via `DOM.describeNode` without running page scripts.
pub(crate) async fn describe_closed_shadow_node(
    handle: &TabHandle,
    raw_backend_node_id: u64,
) -> Result<ClosedNodeMeta, OpError> {
    let described = handle
        .cdp(
            "DOM.describeNode",
            json!({"backendNodeId": raw_backend_node_id}),
        )
        .await?;
    let node = described.get("node").ok_or(OpError::Failed)?;
    let tag_name = node["nodeName"].as_str().unwrap_or("").to_ascii_uppercase();
    let mut input_type = String::from("text");
    let mut disabled = false;
    let mut readonly = false;
    let mut multiple = false;
    let mut webkitdirectory = false;
    let mut contenteditable = false;
    if let Some(attrs) = node["attributes"].as_array() {
        for pair in attrs.chunks_exact(2) {
            let Some(k) = pair[0].as_str() else {
                continue;
            };
            let v = pair[1].as_str().unwrap_or("");
            if k.eq_ignore_ascii_case("type") {
                input_type = v.to_ascii_lowercase();
            } else if k.eq_ignore_ascii_case("disabled")
                || (k.eq_ignore_ascii_case("aria-disabled") && v.eq_ignore_ascii_case("true"))
            {
                disabled = true;
            } else if k.eq_ignore_ascii_case("readonly")
                || (k.eq_ignore_ascii_case("aria-readonly") && v.eq_ignore_ascii_case("true"))
            {
                readonly = true;
            } else if k.eq_ignore_ascii_case("multiple") {
                multiple = true;
            } else if k.eq_ignore_ascii_case("webkitdirectory") {
                webkitdirectory = true;
            } else if k.eq_ignore_ascii_case("contenteditable") && !v.eq_ignore_ascii_case("false")
            {
                contenteditable = true;
            }
        }
    }
    Ok(ClosedNodeMeta {
        tag_name,
        input_type,
        disabled,
        readonly,
        multiple,
        webkitdirectory,
        contenteditable,
    })
}

/// Resolves the CSS viewport center of a pierced closed-shadow node via Raw CDP.
pub(crate) async fn closed_shadow_node_center(
    handle: &TabHandle,
    raw_backend_node_id: u64,
) -> Result<(f64, f64), OpError> {
    let _ = handle
        .cdp(
            "DOM.scrollIntoViewIfNeeded",
            json!({"backendNodeId": raw_backend_node_id}),
        )
        .await;
    let quads = handle
        .cdp(
            "DOM.getContentQuads",
            json!({"backendNodeId": raw_backend_node_id}),
        )
        .await?;
    let first = quads["quads"]
        .as_array()
        .and_then(|q| q.first())
        .and_then(Value::as_array)
        .ok_or(OpError::Failed)?;
    let pts: Vec<f64> = first.iter().filter_map(Value::as_f64).collect();
    quad_center(&pts).ok_or(OpError::Failed)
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
    query: Option<&Value>,
) -> Result<ClosedShadowObserveResult, OpError> {
    let snapshot = handle
        .cdp(
            "DOMSnapshot.captureSnapshot",
            json!({
                "computedStyles": CLOSED_SNAPSHOT_STYLES,
                "includeDOMRects": true,
            }),
        )
        .await?;
    if !has_closed_root(&snapshot) {
        return Ok(ClosedShadowObserveResult::default());
    }
    let metrics = handle.cdp("Page.getLayoutMetrics", json!({})).await?;
    let scale = snapshot_scale(&metrics).ok_or(OpError::Failed)?;
    let policy = (handle.browser.policy)();
    parse_closed_shadow_snapshot(&snapshot, url, &policy.blocked_hosts, query, scale)
        .map_err(|()| OpError::Failed)
}

/// The middle of a quad, wherever it lies: cutting it at the viewport's edge first would move the point.
fn quad_center(quad: &[f64]) -> Option<(f64, f64)> {
    if quad.len() != 8 || quad.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let middle = |from: usize| (quad.iter().skip(from).step_by(2).sum::<f64>() / 4.0).round();
    Some((middle(0), middle(1)))
}

/// The box around a quad, cut at the viewport's top left edges: a mask's rectangle.
fn quad_rect(quad: &[f64]) -> Option<RedactionRect> {
    if quad.len() != 8 || quad.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    let ys = [quad[1], quad[3], quad[5], quad[7]];
    let min = |v: [f64; 4]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let max = |v: [f64; 4]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (left, top) = (min(xs).max(0.0), min(ys).max(0.0));
    let (right, bottom) = (max(xs), max(ys));
    Some(RedactionRect {
        x: left,
        y: top,
        width: (right - left).max(0.0),
        height: (bottom - top).max(0.0),
    })
}

/// Opaque masks over everything a closed shadow root paints: the content quads of its host and of
/// every element and text node inside it, wherever they overflow to. A node without layout paints
/// nothing (the browser has no quads for it); None when the document or a node cannot be read, or
/// the roots hold too many nodes to mask (callers refuse). frames_only covers just the frames in them.
pub(crate) async fn closed_root_masks(
    handle: &TabHandle,
    frames_only: bool,
) -> Option<Vec<RedactionOpaque>> {
    let root = document(handle).await.ok()?;
    let mut masks = Vec::new();
    for id in closed_root_nodes(&root, frames_only)? {
        if tokio::time::Instant::now() >= handle.deadline {
            return None;
        }
        let quads = match handle
            .cdp_raw(
                "DOM.getContentQuads",
                json!({"backendNodeId": id}),
                handle.deadline,
            )
            .await
        {
            Ok(quads) => quads,
            Err(error) if paints_nothing(&error) => continue,
            Err(_) => return None,
        };
        for quad in quads["quads"].as_array()? {
            let points: Vec<f64> = quad.as_array()?.iter().filter_map(Value::as_f64).collect();
            let rect = quad_rect(&points)?;
            if rect.width > 0.0 && rect.height > 0.0 {
                masks.push(RedactionOpaque {
                    reason: "closed_shadow".to_owned(),
                    rect,
                });
            }
        }
    }
    Some(masks)
}

/// Every text node value in document order, every attribute value (kept apart so an attribute
/// never sits between two printed fragments), and the node ids of the pseudo-elements in `root`.
pub(crate) fn strings_and_pseudos(
    root: &Value,
    limit: usize,
) -> Option<(String, String, Vec<i64>)> {
    collect_strings(root, limit, MAX_PSEUDO)
}

fn collect_strings(
    root: &Value,
    limit: usize,
    max_pseudos: usize,
) -> Option<(String, String, Vec<i64>)> {
    let mut out = String::new();
    let mut attrs = String::new();
    let mut pseudos = Vec::new();
    let complete = walk(root, 0, &mut |node| {
        if node["nodeType"].as_u64() == Some(3)
            && let Some(text) = node["nodeValue"].as_str()
        {
            out.push('\n');
            out.push_str(text);
        }
        if let Some(attributes) = node["attributes"].as_array() {
            for value in attributes
                .iter()
                .skip(1)
                .step_by(2)
                .filter_map(Value::as_str)
            {
                attrs.push('\n');
                attrs.push_str(value);
            }
        }
        if node.get("pseudoType").is_some()
            && let Some(id) = node["nodeId"].as_i64()
        {
            pseudos.push(id);
        }
        out.len() + attrs.len() <= limit && pseudos.len() <= max_pseudos
    });
    complete.then_some((out, attrs, pseudos))
}

/// [strings_and_pseudos] without the pseudo-elements, however many there are.
pub(crate) fn strings(root: &Value, limit: usize) -> Option<(String, String)> {
    collect_strings(root, limit, usize::MAX).map(|(text, attrs, _)| (text, attrs))
}

/// A pseudo-element without a box of its own (display: contents, or nothing of it is drawn).
pub(crate) struct Boxless {
    node: i64,
    /// The elements above it that have no box either, outermost first.
    above: Vec<i64>,
}

/// The pseudo-elements of `root` in document order: the backend id of one that `has_box`, else what is needed to read
/// it by itself. None when the tree is too deep or a node has no id.
pub(crate) fn pseudo_elements(
    root: &Value,
    has_box: &dyn Fn(i64) -> bool,
) -> Option<Vec<Result<i64, Boxless>>> {
    fn collect(
        node: &Value,
        depth: usize,
        has_box: &dyn Fn(i64) -> bool,
        above: &mut Vec<i64>,
        found: &mut Vec<Result<i64, Boxless>>,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let boxed = node["backendNodeId"].as_i64().filter(|id| has_box(*id));
        let is_pseudo = node.get("pseudoType").is_some();
        if is_pseudo {
            found.push(match boxed {
                Some(id) => Ok(id),
                None => Err(Boxless {
                    node: node["nodeId"].as_i64()?,
                    above: above.clone(),
                }),
            });
        }
        let hides = !is_pseudo && boxed.is_none() && node["nodeType"].as_u64() == Some(1);
        if hides {
            above.push(node["nodeId"].as_i64()?);
        }
        for child in parts(node) {
            collect(child, depth + 1, has_box, above, found)?;
        }
        if hides {
            above.pop();
        }
        Some(())
    }
    let mut found = Vec::new();
    collect(root, 0, has_box, &mut Vec::new(), &mut found)?;
    Some(found)
}

/// How long turning the style reads off again may take.
const STYLES_OFF_BUDGET: Duration = Duration::from_secs(5);

/// The computed `content` of each pseudo-element (under the media emulated now), appended to
/// `out`; false when any cannot be read.
pub(crate) async fn generated_content(
    handle: &TabHandle,
    pseudos: &[i64],
    out: &mut String,
) -> bool {
    let alone: Vec<Boxless> = pseudos
        .iter()
        .map(|&node| Boxless {
            node,
            above: Vec::new(),
        })
        .collect();
    let Some(contents) = boxless_content(handle, &alone).await else {
        return false;
    };
    for content in contents.into_iter().flatten() {
        out.push('\n');
        out.push_str(&content);
    }
    true
}

/// The text each of `pseudos` adds, None for one that is not drawn or adds none; None when any cannot be read. All of
/// them are read while styles are on once, and styles never stay on: the browser tracks every style sheet for them.
pub(crate) async fn boxless_content(
    handle: &TabHandle,
    pseudos: &[Boxless],
) -> Option<Vec<Option<String>>> {
    let read = read_boxless(handle, pseudos).await;
    let until = Instant::now() + STYLES_OFF_BUDGET;
    let _ = handle
        .browser
        .call_target(&handle.target(), "CSS.disable", json!({}), until)
        .await;
    read
}

async fn read_boxless(handle: &TabHandle, pseudos: &[Boxless]) -> Option<Vec<Option<String>>> {
    handle.cdp("DOM.enable", json!({})).await.ok()?;
    handle.cdp("CSS.enable", json!({})).await.ok()?;
    let mut reads = 0;
    let mut computed = async |node: i64, name: &str| {
        reads += 1;
        if reads > MAX_PSEUDO {
            return None;
        }
        let style = handle
            .cdp("CSS.getComputedStyleForNode", json!({"nodeId": node}))
            .await
            .ok()?;
        let all = style["computedStyle"].as_array().into_iter().flatten();
        let mut value = all.filter(|p| p["name"] == name).map(|p| &p["value"]);
        Some(value.next().and_then(Value::as_str).map(str::to_owned))
    };
    let mut undisplayed: HashMap<i64, bool> = HashMap::new();
    let mut out = Vec::with_capacity(pseudos.len());
    for pseudo in pseudos {
        let mut drawn = true;
        for node in &pseudo.above {
            let off = match undisplayed.get(node) {
                Some(off) => *off,
                None => {
                    let off = computed(*node, "display").await?.as_deref() == Some("none");
                    undisplayed.insert(*node, off);
                    off
                }
            };
            if off {
                drawn = false;
                break;
            }
        }
        let content = if drawn {
            computed(pseudo.node, "content").await?
        } else {
            None
        };
        out.push(content.map(|content| css_content_text(&content)));
    }
    Some(out)
}

/// The text a computed content value prints: its quoted strings decoded and joined (CSS escapes
/// resolved); other tokens (counters, attr(), url()) are kept as written.
pub(crate) fn css_content_text(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' && c != '\'' {
            if !c.is_whitespace() || chars.peek().is_some_and(|n| *n != '"' && *n != '\'') {
                out.push(c);
            }
            continue;
        }
        let quote = c;
        while let Some(c) = chars.next() {
            if c == quote {
                break;
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let mut hex = String::new();
            while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
                hex.extend(chars.next());
            }
            if hex.is_empty() {
                out.extend(chars.next());
            } else {
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "pierce_tests.rs"]
mod tests;
