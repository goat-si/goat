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
