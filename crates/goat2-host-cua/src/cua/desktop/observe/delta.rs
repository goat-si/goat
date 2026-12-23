//! app.observe({ mode: "diff", deltaOnly: true }): what changed since the last read, as nodes.
//!
//! The helper may answer a repeated read itself when no accessibility notification arrived since
//! a recent tree read. Apps do not report every change, so that answer names its basis and the
//! age of the tree, and it leaves everything the host kept from that tree as it was. Every other
//! answer comes from a driver read and compares the rows the host parsed from both reads.

use serde_json::{Map, Value, json};

use super::super::ax_text::is_secure_ax_role_or_subrole;
use super::super::observations::clip_middle;
use super::super::observe_read::DesktopRow;
use super::{ObserveError, err};
use crate::screen::app_basis::BASIS_NOTIFICATIONS;

/// The driver parameter a helper that watches notifications adds to get_window_state.
pub const AX_REVISION_PARAM: &str = "if_ax_revision";
/// Asks for a revision without offering one to compare.
pub const NO_REVISION: &str = "none";
/// More changed nodes than this read better as a whole tree.
const MAX_NODES: usize = 200;
const MAX_NODE_TEXT: usize = 200;
const MAX_LOOSE_TEXT: usize = 2_000;

/// Whether the call asks for a delta. Nothing is sent when it is asked for wrongly.
pub fn delta_only(capture: bool, args: &Map<String, Value>) -> Result<bool, ObserveError> {
    let Some(asked) = args.get("deltaOnly") else {
        return Ok(false);
    };
    let alone = [
        "diff",
        "screenshot",
        "interactiveOnly",
        "after",
        "query",
        "depth",
        "within",
        "since",
        "sinceSnapshotId",
        "diff_from_snapshot_id",
        "query_role",
    ]
    .iter()
    .all(|key| args.get(*key).is_none_or(Value::is_null));
    let mode = args
        .get("mode")
        .is_none_or(|mode| mode.as_str() == Some("diff"));
    if asked != &Value::Bool(true) || !mode || !alone || capture {
        return Err(err(
            "invalid_argument",
            "deltaOnly is true, with mode \"diff\" and no other observe option; nothing was sent.",
        ));
    }
    Ok(true)
}

/// A row as a later read is compared with it. A secure field keeps neither name nor text.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    index: usize,
    role: String,
    id: Option<String>,
    name: String,
    text: Option<String>,
    state: String,
    enabled: Option<bool>,
    selected: Option<bool>,
    focused: bool,
    secure: bool,
}

impl Node {
    fn of(row: &DesktopRow, subrole: Option<&str>) -> Option<Self> {
        let secure = is_secure_ax_role_or_subrole(&row.role, subrole);
        Some(Self {
            index: row.index?,
            role: row.role.clone(),
            id: row.id.clone().filter(|id| !id.is_empty()),
            name: if secure {
                String::new()
            } else {
                row.name.clone()
            },
            text: row.text.clone().filter(|_| !secure),
            state: if secure {
                String::new()
            } else {
                json!([
                    row.actions,
                    row.value_description,
                    row.url,
                    row.selected_text
                ])
                .to_string()
            },
            enabled: row.enabled,
            selected: row.selected,
            focused: row.focused == Some(true),
            secure,
        })
    }

    /// Equal in everything but its number.
    fn same(&self, other: &Self) -> bool {
        self.role == other.role
            && self.id == other.id
            && self.name == other.name
            && self.text == other.text
            && self.state == other.state
            && self.enabled == other.enabled
            && self.selected == other.selected
            && self.focused == other.focused
            && self.secure == other.secure
    }

    fn json(&self) -> Value {
        let mut out = Map::new();
        out.insert("index".into(), json!(self.index));
        out.insert("role".into(), json!(self.role));
        if !self.name.is_empty() {
            out.insert("name".into(), json!(clip_middle(&self.name, MAX_NODE_TEXT)));
        }
        if let Some(text) = &self.text {
            out.insert("text".into(), json!(clip_middle(text, MAX_NODE_TEXT)));
        }
        if self.enabled == Some(false) {
            out.insert("enabled".into(), json!(false));
        }
        if let Some(selected) = self.selected {
            out.insert("selected".into(), json!(selected));
        }
        if self.focused {
            out.insert("focused".into(), json!(true));
        }
        if self.secure {
            out.insert("secure".into(), json!(true));
        }
        Value::Object(out)
    }
}

/// The rows of a whole read, kept for the next delta whether or not the agent was shown them.
#[derive(Debug, Clone)]
pub struct DeltaBase {
    observation_id: String,
    nodes: Vec<Node>,
    /// The tree's lines without a number. None when the driver sent a diff instead of a tree.
    loose: Option<Vec<String>>,
}

impl DeltaBase {
    pub fn new<'a>(
        observation_id: &str,
        rows: &[DesktopRow],
        tree: Option<&str>,
        subrole_of: impl Fn(&str) -> Option<&'a str>,
    ) -> Self {
        Self {
            observation_id: observation_id.to_owned(),
            nodes: rows
                .iter()
                .filter_map(|row| Node::of(row, subrole_of(&row.driver_token)))
                .collect(),
            loose: tree.map(loose_lines),
        }
    }
}

/// Lines that name no element by number: static text the element list does not hold.
fn loose_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !names_a_number(line))
        .map(str::to_owned)
        .collect()
}

fn names_a_number(line: &str) -> bool {
    let rest = line.trim_start_matches(['+', '-', '~', ' ']);
    rest.strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .is_some_and(|(digits, _)| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Debug, Default)]
struct NodeDelta<'a> {
    added: Vec<&'a Node>,
    changed: Vec<&'a Node>,
    removed: Vec<usize>,
    renumbered: bool,
}

/// Aligns both reads from their equal ends, so one new row does not mark every later one. What is
/// left pairs by accessibility id, else by role and name in order, else one to one by role.
fn compare<'a>(old: &[Node], new: &'a [Node]) -> NodeDelta<'a> {
    let head = old.iter().zip(new).take_while(|(a, b)| a.same(b)).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a.same(b))
        .count();
    let mut delta = NodeDelta {
        renumbered: old[..head]
            .iter()
            .zip(&new[..head])
            .chain(old[old.len() - tail..].iter().zip(&new[new.len() - tail..]))
            .any(|(a, b)| a.index != b.index),
        ..NodeDelta::default()
    };
    let mut before: Vec<Option<&Node>> = old[head..old.len() - tail].iter().map(Some).collect();
    let mut after: Vec<Option<&Node>> = new[head..new.len() - tail].iter().map(Some).collect();
    let mut pairs = Vec::new();
    let by_id = |a: &Node, b: &Node| a.id.is_some() && a.id == b.id && a.role == b.role;
    let by_name = |a: &Node, b: &Node| a.id == b.id && a.role == b.role && a.name == b.name;
    for matches in [&by_id as &dyn Fn(&Node, &Node) -> bool, &by_name] {
        for slot in &mut after {
            let Some(node) = *slot else { continue };
            if let Some(found) = before
                .iter_mut()
                .find(|old| old.is_some_and(|old| matches(old, node)))
                && let Some(old) = found.take()
            {
                pairs.push((old, node));
                *slot = None;
            }
        }
    }
    let mut left: Vec<&Node> = before.into_iter().flatten().collect();
    let mut right: Vec<&Node> = after.into_iter().flatten().collect();
    if left.len() == right.len() && left.iter().zip(&right).all(|(a, b)| a.role == b.role) {
        pairs.extend(left.drain(..).zip(right.drain(..)));
    }
    for (old, node) in pairs {
        delta.renumbered |= old.index != node.index;
        if !old.same(node) {
            delta.changed.push(node);
        }
    }
    delta.changed.sort_by_key(|node| node.index);
    delta.added = right;
    delta.removed = left.iter().map(|node| node.index).collect();
    delta
}

/// How the driver answered the read a delta is made from.
pub(super) struct DeltaRead<'a> {
    pub(super) base: Option<&'a DeltaBase>,
    /// The observation the caller compares with.
    pub(super) base_id: Option<&'a str>,
    /// Rows of this read; None when it was cut, degraded or of another window.
    pub(super) current: Option<&'a DeltaBase>,
    /// The driver's own diff and whether it said nothing changed.
    pub(super) driver_diff: Option<(&'a str, bool)>,
    /// What the ordinary answer costs, in bytes.
    pub(super) whole_bytes: usize,
}

/// Adds unchanged, basis and the node lists to an ordinary observation.
pub(super) fn describe(value: &mut Map<String, Value>, read: &DeltaRead<'_>) {
    value.insert("basis".into(), json!("tree"));
    value.insert("unchanged".into(), json!(false));
    let reset = |value: &mut Map<String, Value>, reason: &str| {
        value.entry("resetReason").or_insert_with(|| json!(reason));
    };
    if let Some((_, true)) = read.driver_diff {
        value.insert("unchanged".into(), json!(true));
        value.insert(
            "nodeDelta".into(),
            json!({"added": [], "changed": [], "removed": []}),
        );
        return;
    }
    let Some(current) = read.current else {
        return reset(
            value,
            "full read: this read was cut or covers another window",
        );
    };
    let Some(base) = read
        .base
        .filter(|base| Some(base.observation_id.as_str()) == read.base_id)
    else {
        return reset(value, "full read: no earlier whole read to compare with");
    };
    let delta = compare(&base.nodes, &current.nodes);
    let loose = match (read.driver_diff, &base.loose, &current.loose) {
        (Some((diff, _)), _, _) => Some(loose_lines(diff)),
        (None, Some(old), Some(new)) => Some(
            new.iter()
                .filter(|line| !old.contains(line))
                .map(|line| format!("+ {line}"))
                .chain(
                    old.iter()
                        .filter(|line| !new.contains(line))
                        .map(|line| format!("- {line}")),
                )
                .collect(),
        ),
        _ => None,
    };
    let nodes = json!({
        "added": delta.added.iter().map(|n| n.json()).collect::<Vec<_>>(),
        "changed": delta.changed.iter().map(|n| n.json()).collect::<Vec<_>>(),
        "removed": delta.removed,
    });
    let count = delta.added.len() + delta.changed.len() + delta.removed.len();
    let bytes = serde_json::to_vec(&nodes).map_or(usize::MAX, |b| b.len());
    if count > MAX_NODES || (count > 1 && bytes * 2 > read.whole_bytes.max(1_024)) {
        return reset(value, "full read: most rows changed");
    }
    // Only two whole trees with equal text, or the driver itself, can say nothing changed.
    let unchanged = count == 0
        && !delta.renumbered
        && read.driver_diff.is_none()
        && base.loose.is_some()
        && base.loose == current.loose;
    value.insert("unchanged".into(), json!(unchanged));
    value.insert("nodeDelta".into(), nodes);
    if delta.renumbered {
        value.insert("renumbered".into(), json!(true));
    }
    let loose = loose.unwrap_or_default().join("\n");
    if !loose.is_empty() {
        value.insert(
            "otherChanges".into(),
            json!(clip_middle(&loose, MAX_LOOSE_TEXT)),
        );
    }
}

/// The observation the caller already has, when the helper answered that nothing was reported.
pub(super) fn from_notifications(
    state: &Map<String, Value>,
    observation_id: &str,
    snapshot: &str,
    pid: u64,
    window_id: u64,
    revision: &str,
) -> Option<Map<String, Value>> {
    let proof = state.get("ax_unchanged")?;
    let same = state.get("pid").and_then(Value::as_u64) == Some(pid)
        && state.get("window_id").and_then(Value::as_u64) == Some(window_id)
        && state.get("snapshot_id").and_then(Value::as_str) == Some(snapshot)
        && state.get("ax_revision").and_then(Value::as_str) == Some(revision)
        && state.get("since_status").and_then(Value::as_str) == Some("no_change")
        && proof.get("basis").and_then(Value::as_str) == Some(BASIS_NOTIFICATIONS);
    let age = proof
        .get("tree_age_ms")
        .and_then(Value::as_u64)
        .filter(|_| same)?;
    json!({
        "mode": "diff",
        "observationId": observation_id,
        "baseObservationId": observation_id,
        "axRevision": revision,
        "unchanged": true,
        "basis": BASIS_NOTIFICATIONS,
        "treeAgeMs": age,
        "nodeDelta": {"added": [], "changed": [], "removed": []},
    })
    .as_object()
    .cloned()
}

#[cfg(test)]
#[path = "delta_tests.rs"]
mod tests;
