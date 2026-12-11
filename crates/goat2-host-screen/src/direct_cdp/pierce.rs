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
    let children = ["children", "shadowRoots", "pseudoElements"]
        .iter()
        .filter_map(|key| node[*key].as_array())
        .flatten()
        .chain(node.get("contentDocument"))
        .chain(node.get("templateContent"));
    for child in children {
        if !walk(child, depth + 1, visit) {
            return false;
        }
    }
    true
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
pub(crate) fn closed_root_nodes(root: &Value) -> Option<Vec<u64>> {
    let mut ids = Vec::new();
    let mut ok = true;
    let complete = walk(root, 0, &mut |node| {
        for shadow in node["shadowRoots"].as_array().into_iter().flatten() {
            if shadow["shadowRootType"] != "closed" {
                continue;
            }
            ids.extend(node["backendNodeId"].as_u64());
            ok &= walk(shadow, 0, &mut |inner| {
                if matches!(inner["nodeType"].as_u64(), Some(1 | 3)) {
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
    "paypal.com",
    "braintreegateway.com",
    "adyen.com",
    "square.com",
    "squareup.com",
    "tosspayments.com",
    "inicis.com",
    "kginicis.com",
    "nicepay.co.kr",
    "kcp.co.kr",
    "danal.co.kr",
    "kakaopay.com",
    "pay.naver.com",
    "payco.com",
    "iamport.kr",
    "portone.io",
    "1password.com",
    "bitwarden.com",
    "lastpass.com",
    "dashlane.com",
    "keepersecurity.com",
    "recaptcha.net",
    "hcaptcha.com",
    "challenges.cloudflare.com",
    "niceid.co.kr",
    "kmcert.com",
    "sci.co.kr",
    "passauth.co.kr",
];

const SENSITIVE_HOST_LABELS: &[&str] = &[
    "auth", "oauth", "login", "signin", "sso", "idp", "identity", "passkey", "pay", "payment",
    "payments", "checkout", "billing", "pg", "card", "vault", "cert",
];

pub(crate) fn is_sensitive_origin(url_str: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url_str) else {
        return true;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return true;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return true;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return true;
    };
    if let Some(first_label) = host.split('.').next()
        && SENSITIVE_HOST_LABELS.contains(&first_label)
    {
        return true;
    }
    SENSITIVE_HOST_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
}

fn attr_value<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    let attrs = node["attributes"].as_array()?;
    let mut i = 0;
    while i + 1 < attrs.len() {
        if attrs[i]
            .as_str()
            .is_some_and(|k| k.eq_ignore_ascii_case(name))
        {
            return attrs[i + 1].as_str();
        }
        i += 2;
    }
    None
}

fn is_sensitive_closed_field(node: &Value) -> bool {
    let tag = node["nodeName"].as_str().unwrap_or("");
    let input_type = attr_value(node, "type")
        .unwrap_or("text")
        .to_ascii_lowercase();
    if tag.eq_ignore_ascii_case("INPUT")
        && matches!(
            input_type.as_str(),
            "checkbox"
                | "radio"
                | "button"
                | "submit"
                | "reset"
                | "image"
                | "range"
                | "color"
                | "file"
        )
    {
        return false;
    }
    if input_type == "password" {
        return true;
    }
    let ac = attr_value(node, "autocomplete")
        .unwrap_or("")
        .to_ascii_lowercase();
    if [
        "current-password",
        "new-password",
        "one-time-code",
        "cc-number",
        "cc-csc",
        "cc-exp",
        "cc-name",
    ]
    .iter()
    .any(|tok| ac.contains(tok))
    {
        return true;
    }
    for key in ["name", "id", "aria-label", "placeholder", "title"] {
        if let Some(val) = attr_value(node, key) {
            let lower = val.to_ascii_lowercase();
            if [
                "password",
                "passwd",
                "passcode",
                "secret",
                "token",
                "otp",
                "totp",
                "2fa",
                "cvv",
                "cvc",
                "card",
                "ssn",
                "api_key",
                "apikey",
                "비밀번호",
                "패스워드",
                "인증번호",
            ]
            .iter()
            .any(|hint| lower.contains(hint))
            {
                return true;
            }
        }
    }
    false
}

fn closed_node_states(node: &Value) -> Vec<&'static str> {
    let mut states = Vec::new();
    if attr_value(node, "disabled").is_some() || attr_value(node, "aria-disabled") == Some("true") {
        states.push("disabled");
    }
    if attr_value(node, "checked").is_some() || attr_value(node, "aria-checked") == Some("true") {
        states.push("checked");
    }
    if attr_value(node, "aria-checked") == Some("mixed")
        || attr_value(node, "aria-pressed") == Some("mixed")
    {
        states.push("mixed");
    }
    if attr_value(node, "aria-expanded") == Some("true") {
        states.push("expanded");
    } else if attr_value(node, "aria-expanded") == Some("false") {
        states.push("collapsed");
    }
    if attr_value(node, "aria-pressed") == Some("true") {
        states.push("pressed");
    }
    if attr_value(node, "aria-selected") == Some("true") {
        states.push("selected");
    }
    if attr_value(node, "readonly").is_some() || attr_value(node, "aria-readonly") == Some("true") {
        states.push("readonly");
    }
    if attr_value(node, "required").is_some() || attr_value(node, "aria-required") == Some("true") {
        states.push("required");
    }
    if attr_value(node, "aria-invalid").is_some_and(|v| !v.is_empty() && v != "false") {
        states.push("invalid");
    }
    if attr_value(node, "aria-modal") == Some("true") {
        states.push("modal");
    }
    states
}

fn collect_closed_subtree_elements(
    node: &Value,
    parent_backend: Option<u64>,
    in_field: bool,
    out: &mut Vec<Value>,
    secrets: &mut Vec<String>,
) {
    if out.len() >= MAX_CLOSED_NODES {
        return;
    }
    let node_type = node["nodeType"].as_u64().unwrap_or(0);
    let backend = node["backendNodeId"].as_u64();
    if node_type == 3 {
        if !in_field
            && let Some(text) = node["nodeValue"].as_str()
            && let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ")
            && !trimmed.is_empty()
            && let Some(bid) = backend
        {
            out.push(json!({
                "frameId": "main",
                "backendNodeId": bid,
                "parentBackendNodeId": parent_backend,
                "role": "text",
                "text": trimmed,
            }));
        }
        return;
    }
    let mut next_parent = parent_backend;
    let mut next_in_field = in_field;
    if node_type == 1 {
        let tag = node["nodeName"].as_str().unwrap_or("").to_ascii_uppercase();
        if matches!(
            tag.as_str(),
            "SCRIPT" | "STYLE" | "NOSCRIPT" | "TEMPLATE" | "HEAD" | "TITLE" | "META" | "LINK"
        ) || attr_value(node, "hidden").is_some()
        {
            return;
        }
        let input_type = attr_value(node, "type")
            .unwrap_or("text")
            .to_ascii_lowercase();
        let editable = attr_value(node, "contenteditable").is_some_and(|v| v != "false");
        let is_button_input = tag == "INPUT"
            && matches!(input_type.as_str(), "button" | "submit" | "reset" | "image");
        let is_field = tag == "TEXTAREA"
            || tag == "SELECT"
            || (tag == "INPUT" && input_type != "hidden" && !is_button_input)
            || editable;
        if tag == "INPUT" && input_type == "hidden" {
            if is_sensitive_closed_field(node)
                && let Some(val) = attr_value(node, "value").filter(|v| v.len() >= 3)
            {
                secrets.push(val.to_owned());
            }
            return;
        }
        let explicit_role = attr_value(node, "role")
            .and_then(|r| r.split_whitespace().next())
            .map(str::to_ascii_lowercase);
        let role = explicit_role.unwrap_or_else(|| match tag.as_str() {
            "BUTTON" => "button".to_owned(),
            "A" if attr_value(node, "href").is_some() => "link".to_owned(),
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
            t if t.len() == 2 && t.starts_with('H') && matches!(t.as_bytes()[1], b'1'..=b'6') => {
                "heading".to_owned()
            }
            _ if editable => "textbox".to_owned(),
            _ => "generic".to_owned(),
        });
        if is_field && !in_field {
            next_in_field = true;
            if let Some(bid) = backend {
                let sensitive = is_sensitive_closed_field(node);
                let val = attr_value(node, "value").unwrap_or("");
                if sensitive && val.len() >= 3 {
                    secrets.push(val.to_owned());
                }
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
                let checked = attr_value(node, "checked").is_some()
                    || attr_value(node, "aria-checked") == Some("true");
                let mut entry = json!({
                    "frameId": "main",
                    "backendNodeId": bid,
                    "parentBackendNodeId": parent_backend,
                    "role": role,
                    "field": {
                        "kind": kind,
                        "filled": if matches!(kind, "checkbox" | "radio") { checked } else { !val.is_empty() },
                    }
                });
                if matches!(kind, "checkbox" | "radio") {
                    entry["field"]["checked"] = json!(checked);
                }
                if attr_value(node, "required").is_some()
                    || attr_value(node, "aria-required") == Some("true")
                {
                    entry["field"]["required"] = json!(true);
                }
                if sensitive {
                    entry["sensitive"] = json!(true);
                } else if let Some(label) = attr_value(node, "aria-label")
                    .or_else(|| attr_value(node, "placeholder"))
                    .or_else(|| attr_value(node, "title"))
                    .filter(|s| !s.trim().is_empty())
                {
                    entry["name"] = json!(label.trim());
                }
                let states = closed_node_states(node);
                if !states.is_empty() {
                    entry["states"] = json!(states);
                }
                out.push(entry);
                next_parent = Some(bid);
            }
        } else if !in_field
            && role != "generic"
            && let Some(bid) = backend
        {
            let mut entry = json!({
                "frameId": "main",
                "backendNodeId": bid,
                "parentBackendNodeId": parent_backend,
                "role": role,
            });
            if let Some(label) = attr_value(node, "aria-label")
                .or_else(|| attr_value(node, "alt"))
                .or_else(|| attr_value(node, "title"))
                .filter(|s| !s.trim().is_empty())
            {
                entry["name"] = json!(label.trim());
            }
            if tag == "A"
                && let Some(href) = attr_value(node, "href")
            {
                entry["href"] = json!(href);
            }
            if tag.len() == 2
                && tag.starts_with('H')
                && let Some(lvl) = tag.as_bytes()[1].checked_sub(b'0')
                && (1..=6).contains(&lvl)
            {
                entry["level"] = json!(lvl);
            }
            let states = closed_node_states(node);
            if !states.is_empty() {
                entry["states"] = json!(states);
            }
            out.push(entry);
            next_parent = Some(bid);
        }
    }
    for key in ["shadowRoots", "children"] {
        for child in node[key].as_array().into_iter().flatten() {
            collect_closed_subtree_elements(child, next_parent, next_in_field, out, secrets);
        }
    }
}

/// Offset applied to Raw CDP backendNodeIds returned for pierced closed-shadow elements so they
/// never collide with `observe.js`'s synthetic isolated-world element registry ids (1, 2, 3, ...).
pub(crate) const CLOSED_SHADOW_ID_OFFSET: u64 = 1_000_000_000;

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
    let rect = quad_rect(&pts).ok_or(OpError::Failed)?;
    Ok((
        (rect.x + rect.width / 2.0).round(),
        (rect.y + rect.height / 2.0).round(),
    ))
}

/// Raw CDP closed shadow DOM observation for `direct_cdp`:
/// - On sensitive origins: emits one `omitted: "closed_shadow"` per closed host, leaking nothing.
/// - On non-sensitive origins: pierces closed shadow trees via `DOM.getDocument({ pierce: true })`
///   with full sensitive-field masking and live `DOM.getContentQuads` bounds.
pub(crate) async fn closed_shadow_observe_elements(
    handle: &TabHandle,
    url: &str,
) -> (Vec<Value>, Vec<String>) {
    let Ok(root) = document(handle).await else {
        return (Vec::new(), Vec::new());
    };
    let mut hosts: Vec<(Option<u64>, Value)> = Vec::new();
    let complete = walk(&root, 0, &mut |node| {
        for shadow in node["shadowRoots"].as_array().into_iter().flatten() {
            if shadow["shadowRootType"] == "closed" {
                hosts.push((node["backendNodeId"].as_u64(), shadow.clone()));
            }
        }
        hosts.len() <= 256
    });
    if !complete || hosts.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if is_sensitive_origin(url) {
        let omitted = hosts
            .into_iter()
            .filter_map(|(host_id, shadow)| {
                let bid = shadow["backendNodeId"].as_u64().or(host_id)?;
                Some(json!({
                    "frameId": "main",
                    "backendNodeId": bid,
                    "parentBackendNodeId": host_id,
                    "role": "generic",
                    "omitted": "closed_shadow",
                }))
            })
            .collect();
        return (omitted, Vec::new());
    }
    let mut elements = Vec::new();
    let mut secrets = Vec::new();
    for (host_id, shadow) in &hosts {
        collect_closed_subtree_elements(shadow, *host_id, false, &mut elements, &mut secrets);
    }
    for el in &mut elements {
        if tokio::time::Instant::now() >= handle.deadline {
            break;
        }
        let Some(raw_bid) = el["backendNodeId"].as_u64() else {
            continue;
        };
        if let Ok(quads) = handle
            .browser
            .conn
            .call(
                Some(&handle.session_id),
                "DOM.getContentQuads",
                json!({"backendNodeId": raw_bid}),
                handle.deadline,
            )
            .await
            && let Some(first) = quads["quads"].as_array().and_then(|q| q.first())
            && let Some(pts) = first.as_array()
        {
            let nums: Vec<f64> = pts.iter().filter_map(Value::as_f64).collect();
            if let Some(rect) = quad_rect(&nums) {
                el["bounds"] = json!({
                    "x": rect.x.round(),
                    "y": rect.y.round(),
                    "width": rect.width.round(),
                    "height": rect.height.round(),
                });
            }
        }
        el["backendNodeId"] = json!(CLOSED_SHADOW_ID_OFFSET.saturating_add(raw_bid));
    }
    (elements, secrets)
}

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
/// the roots hold too many nodes to mask (callers refuse).
pub(crate) async fn closed_root_masks(handle: &TabHandle) -> Option<Vec<RedactionOpaque>> {
    let root = document(handle).await.ok()?;
    let mut masks = Vec::new();
    for id in closed_root_nodes(&root)? {
        if tokio::time::Instant::now() >= handle.deadline {
            return None;
        }
        let quads = match handle
            .browser
            .conn
            .call(
                Some(&handle.session_id),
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
        out.len() + attrs.len() <= limit && pseudos.len() <= MAX_PSEUDO
    });
    complete.then_some((out, attrs, pseudos))
}

/// The computed `content` of each pseudo-element (under the media emulated now), appended to
/// `out`; false when any cannot be read.
pub(crate) async fn generated_content(
    handle: &TabHandle,
    pseudos: &[i64],
    out: &mut String,
) -> bool {
    if handle.cdp("DOM.enable", json!({})).await.is_err()
        || handle.cdp("CSS.enable", json!({})).await.is_err()
    {
        return false;
    }
    for id in pseudos {
        let Ok(style) = handle
            .cdp("CSS.getComputedStyleForNode", json!({"nodeId": id}))
            .await
        else {
            return false;
        };
        let content = style["computedStyle"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["name"] == "content")
            .and_then(|p| p["value"].as_str());
        if let Some(content) = content {
            out.push('\n');
            out.push_str(&css_content_text(content));
        }
    }
    true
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
