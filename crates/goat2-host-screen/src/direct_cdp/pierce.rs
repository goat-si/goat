//! What only the browser's own DOM shows: closed shadow roots and CSS generated content.
//!
//! `DOM.getDocument {depth: -1, pierce: true}` returns every node, closed shadow roots and
//! same-process frame documents included; page scripts and the isolated world cannot see inside a
//! closed root. Screenshots mask each closed root's host box; pdf checks every string, generated
//! content included, before it prints.

mod nodes;
mod origin;
mod pseudo;
mod snapshot;
mod snapshot_emit;

pub(crate) use self::nodes::{
    closed_root_masks, closed_shadow_node_center, describe_closed_shadow_node,
};
pub(crate) use self::origin::is_sensitive_origin;
pub(crate) use self::pseudo::{
    boxless_content, css_content_text, generated_content, pseudo_elements, strings,
    strings_and_pseudos,
};
pub(crate) use self::snapshot::closed_shadow_observe_elements;

#[cfg(test)]
use self::nodes::quad_rect;
#[cfg(test)]
use self::origin::SENSITIVE_HOST_SUFFIXES;
#[cfg(test)]
use self::snapshot::parse_closed_shadow_snapshot;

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
    parts(node).all(|child| walk(child, depth + 1, visit))
}

/// The nodes right below `node`, its generated texts where they are drawn: ::after behind everything else.
fn parts(node: &Value) -> impl Iterator<Item = &Value> {
    let all = |key: &str| node[key].as_array().into_iter().flatten();
    let is_last = |pseudo: &&Value| pseudo["pseudoType"] == "after";
    all("pseudoElements")
        .filter(move |pseudo| !is_last(pseudo))
        .chain(all("children"))
        .chain(all("shadowRoots"))
        .chain(node.get("contentDocument"))
        .chain(node.get("templateContent"))
        .chain(all("pseudoElements").filter(is_last))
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

/// Offset applied to Raw CDP backendNodeIds returned for pierced closed-shadow elements so they
/// never collide with `observe.js`'s synthetic isolated-world element registry ids (1, 2, 3, ...).
pub(crate) const CLOSED_SHADOW_ID_OFFSET: u64 = 1_000_000_000;

#[cfg(test)]
#[path = "pierce_tests.rs"]
mod tests;
