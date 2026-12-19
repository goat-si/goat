//! Bounded AX tree formatting (`limit` node cap), exact DOM numeric string reconciliation for
//! `<input type="number|range">` (`spinbutton`/`slider`), and completed eval timer cleanup.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio::task::JoinHandle;

/// Formatting bounds for CDP `Accessibility.*` trees.
#[derive(Clone, Copy, Debug)]
pub struct AxFormatOptions {
    pub limit: usize,
    pub max_depth: usize,
}

impl Default for AxFormatOptions {
    fn default() -> Self {
        Self {
            limit: 512,
            max_depth: 64,
        }
    }
}

/// Bounded formatted accessibility tree summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormattedAxTree {
    pub lines: Vec<String>,
    pub node_count: usize,
    pub truncated: bool,
    pub omitted_count: usize,
}

fn node_is_protected(node: &Value) -> bool {
    node.get("properties")
        .and_then(Value::as_array)
        .is_some_and(|props| {
            props.iter().any(|prop| {
                let name = prop.get("name").and_then(Value::as_str).unwrap_or("");
                let val_bool = prop
                    .pointer("/value/value")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let val_str = prop
                    .pointer("/value/value")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                (name == "protected" && val_bool)
                    || (name == "roleDescription"
                        && val_str.to_ascii_lowercase().contains("password"))
            })
        })
}

/// Replaces Chromium's 32-bit float-rounded AX values on `spinbutton` and `slider` nodes with
/// exact DOM `el.value` strings (preserving 64-bit integer precision), skipping protected nodes
/// and Luhn card numbers.
pub fn apply_exact_numeric_values(ax_tree: &mut Value, dom_values: &HashMap<u64, String>) {
    if dom_values.is_empty() {
        return;
    }
    let Some(holder) = ax_tree.as_object_mut() else {
        return;
    };
    let mut nodes: Vec<&mut Value> = Vec::new();
    for (key, value) in holder.iter_mut() {
        match (key.as_str(), value) {
            ("nodes", Value::Array(arr)) => nodes.extend(arr.iter_mut()),
            ("node", node @ Value::Object(_)) => nodes.push(node),
            _ => {}
        }
    }
    for node in nodes {
        if node_is_protected(node) {
            continue;
        }
        let role = node
            .pointer("/role/value")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !matches!(role, "spinbutton" | "slider") {
            continue;
        }
        let Some(bid) = node.get("backendDOMNodeId").and_then(Value::as_u64) else {
            continue;
        };
        let Some(exact) = dom_values.get(&bid) else {
            continue;
        };
        if super::redact::contains_luhn_card_number(exact) {
            continue;
        }
        node["value"] = json!({"type": "string", "value": exact});
    }
}

fn format_ax_line(node: &Value, depth: usize) -> String {
    let indent = "  ".repeat(depth);
    let role = node
        .pointer("/role/value")
        .and_then(Value::as_str)
        .unwrap_or("generic");
    let protected = node_is_protected(node);
    let mut line = format!("{indent}{role}");
    if let Some(name) = node
        .pointer("/name/value")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let safe_name = super::redact::mask_password_bullets(name);
        line.push_str(&format!(" {safe_name:?}"));
    }
    if let Some(val) = node.pointer("/value/value") {
        match val {
            Value::String(s) if !s.is_empty() => {
                if protected {
                    line.push_str(&format!(" value={:?}", super::redact::FIXED_PASSWORD_MASK));
                } else {
                    let safe_val = super::redact::mask_password_bullets(s);
                    line.push_str(&format!(" value={safe_val:?}"));
                }
            }
            Value::Number(n) => {
                if protected {
                    line.push_str(&format!(" value={:?}", super::redact::FIXED_PASSWORD_MASK));
                } else {
                    line.push_str(&format!(" value={n}"));
                }
            }
            _ => {}
        }
    }
    line
}

/// Marks every descendant of a depth-pruned node as visited and counts non-ignored omitted nodes
/// so depth-capped subtrees are never re-emitted at depth 0 as disconnected roots.
fn mark_pruned_subtree<'a>(
    children: &'a [Value],
    by_id: &HashMap<&'a str, &'a Value>,
    visited: &mut HashSet<&'a str>,
    omitted_count: &mut usize,
) {
    let mut queue: Vec<&'a str> = children.iter().filter_map(Value::as_str).collect();
    while let Some(cid) = queue.pop() {
        if !visited.insert(cid) {
            continue;
        }
        let Some(node) = by_id.get(cid).copied() else {
            continue;
        };
        if !node
            .get("ignored")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            *omitted_count = omitted_count.saturating_add(1);
        }
        if let Some(grandkids) = node.get("childIds").and_then(Value::as_array) {
            for gcid in grandkids.iter().filter_map(Value::as_str) {
                if !visited.contains(gcid) {
                    queue.push(gcid);
                }
            }
        }
    }
}

/// Formats a CDP AX tree (`{ "nodes": [...] }`) respecting `opts.limit` and `opts.max_depth`,
/// guarding against cyclic `childIds`.
pub fn format_ax_tree_bounded(ax_tree: &Value, opts: &AxFormatOptions) -> FormattedAxTree {
    let Some(nodes) = ax_tree.get("nodes").and_then(Value::as_array) else {
        return FormattedAxTree::default();
    };
    if nodes.is_empty() {
        return FormattedAxTree::default();
    }

    let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(nodes.len());
    let mut child_referenced: HashSet<&str> = HashSet::new();
    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, node);
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            for cid in children.iter().filter_map(Value::as_str) {
                child_referenced.insert(cid);
            }
        }
    }

    let mut roots: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.get("nodeId").and_then(Value::as_str))
        .filter(|id| !child_referenced.contains(id))
        .collect();
    if roots.is_empty()
        && let Some(first_id) = nodes
            .first()
            .and_then(|n| n.get("nodeId"))
            .and_then(Value::as_str)
    {
        roots.push(first_id);
    }

    let mut visited: HashSet<&str> = HashSet::with_capacity(nodes.len());
    let mut stack: Vec<(&str, usize)> = roots.into_iter().rev().map(|id| (id, 0)).collect();
    let mut lines = Vec::new();
    let mut omitted_count = 0usize;

    while let Some((id, depth)) = stack.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(node) = by_id.get(id).copied() else {
            continue;
        };
        let ignored = node
            .get("ignored")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !ignored {
            if lines.len() < opts.limit {
                lines.push(format_ax_line(node, depth));
            } else {
                omitted_count = omitted_count.saturating_add(1);
            }
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            if depth < opts.max_depth {
                for cid in children.iter().rev().filter_map(Value::as_str) {
                    if !visited.contains(cid) {
                        stack.push((cid, depth + 1));
                    }
                }
            } else {
                mark_pruned_subtree(children, &by_id, &mut visited, &mut omitted_count);
            }
        }
    }

    // Account for any disconnected non-ignored nodes that were not reached from roots.
    for node in nodes {
        let Some(id) = node.get("nodeId").and_then(Value::as_str) else {
            continue;
        };
        if visited.contains(id)
            || node
                .get("ignored")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            continue;
        }
        if lines.len() < opts.limit {
            lines.push(format_ax_line(node, 0));
        } else {
            omitted_count = omitted_count.saturating_add(1);
        }
    }

    let node_count = lines.len();
    FormattedAxTree {
        lines,
        node_count,
        truncated: omitted_count > 0,
        omitted_count,
    }
}

/// Tracks active eval/wait timer tasks so completed or cancelled timers are always cleaned up.
#[derive(Default)]
pub struct EvalTimerRegistry {
    next_id: u64,
    active: HashMap<u64, JoinHandle<()>>,
}

impl EvalTimerRegistry {
    pub fn register(&mut self, handle: JoinHandle<()>) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.active.insert(id, handle);
        id
    }

    pub fn complete(&mut self, id: u64) {
        if let Some(handle) = self.active.remove(&id) {
            handle.abort();
        }
    }

    pub fn cancel_all(&mut self) {
        for (_, handle) in self.active.drain() {
            handle.abort();
        }
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

impl Drop for EvalTimerRegistry {
    fn drop(&mut self) {
        self.cancel_all();
    }
}
