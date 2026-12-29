//! Closed-shadow node metadata inspection, viewport center resolution, and opaque screenshot masks.

use serde_json::{Value, json};

use super::{closed_root_nodes, document, paints_nothing};
use crate::direct_cdp::scripts::{RedactionOpaque, RedactionRect};
use crate::direct_cdp::tab::{OpError, TabHandle};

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

/// The middle of a quad, wherever it lies: cutting it at the viewport's edge first would move the point.
fn quad_center(quad: &[f64]) -> Option<(f64, f64)> {
    if quad.len() != 8 || quad.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let middle = |from: usize| (quad.iter().skip(from).step_by(2).sum::<f64>() / 4.0).round();
    Some((middle(0), middle(1)))
}

/// The box around a quad, cut at the viewport's top left edges: a mask's rectangle.
pub(super) fn quad_rect(quad: &[f64]) -> Option<RedactionRect> {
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
