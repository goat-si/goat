//! Pierced document string extraction and CSS pseudo-element generated-content reading.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{MAX_DEPTH, MAX_PSEUDO, parts, walk};
use crate::direct_cdp::tab::TabHandle;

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
