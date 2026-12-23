//! What changed in a window's tree since the last whole read, worked out by the host.
//!
//! The driver answers a repeated read with its own diff when it can. When it sends the whole tree
//! instead (no diff support, an expired snapshot, rows it could not name), the host compares that
//! tree with the last one the agent was shown. Rows are compared by the number they carry, so a row
//! the diff leaves out reads exactly as before, number included. Anything else is a whole read.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::super::observe_read::DesktopRow;
use super::super::selected_rows::mark_selected_rows;

/// Depth, number and the rest of a numbered line ("  - [3] AXButton").
fn numbered(line: &str) -> Option<(usize, usize, &str)> {
    let rest = line.trim_start_matches(' ');
    let depth = line.len() - rest.len();
    let (digits, body) = rest.strip_prefix("- [")?.split_once("] ")?;
    let index = digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()?;
    Some((depth, index, body))
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    depth: usize,
    /// Its line without the number, and any lines under it that carry none.
    body: String,
    /// What the line may shorten or leave out.
    state: String,
}

/// A whole tree by row number.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRows {
    rows: BTreeMap<usize, Row>,
    focused: Option<usize>,
}

/// The last whole tree of a window, and whether the agent has seen it.
#[derive(Debug, Clone)]
pub struct ShownTree {
    pub observation_id: String,
    pub snapshot_id: Option<String>,
    pub rows: TreeRows,
    /// The text the read returned: the tree, or its changes against a tree already shown.
    pub text: String,
    pub shown: bool,
}

impl ShownTree {
    /// Marks the tree as seen when a finished cell returned its text, uncut.
    pub fn note_shown(&mut self, value: &Value) {
        self.shown = self.shown || (!self.text.is_empty() && carries(value, &self.text));
    }
}

fn carries(value: &Value, text: &str) -> bool {
    match value {
        Value::String(s) => s.contains(text),
        Value::Array(items) => items.iter().any(|v| carries(v, text)),
        Value::Object(map) => map.values().any(|v| carries(v, text)),
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
pub struct HostDiff {
    pub text: String,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

impl HostDiff {
    pub fn counts(&self) -> Value {
        json!({"added": self.added, "changed": self.changed, "removed": self.removed})
    }
}

/// Reads a tree's rows, or None when its lines cannot be told apart by number.
pub fn tree_rows(text: &str, elements: &[DesktopRow]) -> Option<TreeRows> {
    let by_index: HashMap<usize, &DesktopRow> = elements
        .iter()
        .filter_map(|e| Some((e.index?, e)))
        .collect();
    let mut rows: BTreeMap<usize, Row> = BTreeMap::new();
    let mut last = None;
    for line in mark_selected_rows(text, elements).split('\n') {
        let Some((depth, index, body)) = numbered(line) else {
            rows.get_mut(&last?)?.body.push_str(&format!("\n{line}"));
            continue;
        };
        // Numbers rise down the tree, so a diff keeps the order of the rows.
        if last.is_some_and(|last| index <= last) {
            return None;
        }
        last = Some(index);
        let state = by_index.get(&index).map_or_else(String::new, |e| {
            json!([
                e.role,
                e.name,
                e.text,
                e.actions,
                e.enabled,
                e.selected,
                e.value_description,
                e.url,
                e.id
            ])
            .to_string()
        });
        rows.insert(
            index,
            Row {
                depth,
                body: body.to_owned(),
                state,
            },
        );
    }
    let focused = elements
        .iter()
        .find(|e| e.focused == Some(true))
        .and_then(|e| e.index);
    (!rows.is_empty()).then_some(TreeRows { rows, focused })
}

/// The changes from `base` to `current`, or why the whole tree is the better answer.
pub fn compare(
    base: &TreeRows,
    current: &TreeRows,
    whole_bytes: usize,
) -> Result<HostDiff, &'static str> {
    let mut lines: Vec<String> = Vec::new();
    let (mut added, mut changed, mut removed) = (0, 0, 0);
    let mut numbers: Vec<usize> = base
        .rows
        .keys()
        .chain(current.rows.keys())
        .copied()
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    for index in numbers {
        match (base.rows.get(&index), current.rows.get(&index)) {
            (None, Some(row)) => {
                added += 1;
                lines.push(format!("+ [{index}] {}", row.body));
            }
            (Some(row), None) => {
                removed += 1;
                let first = row.body.split('\n').next().unwrap_or("");
                lines.push(format!("- [{index}] {first}"));
            }
            (Some(old), Some(new)) if old != new => {
                if old.depth != new.depth {
                    return Err("rows moved in the tree");
                }
                changed += 1;
                let more = if old.body == new.body {
                    " (changed in a part this line leaves out)"
                } else {
                    ""
                };
                lines.push(format!("~ [{index}] {}{more}", new.body));
            }
            _ => {}
        }
    }
    if base.focused != current.focused {
        lines.push(match current.focused {
            Some(index) => format!("focused element is [{index}]"),
            None => "nothing has focus".to_owned(),
        });
    }
    let text = lines.join("\n");
    if text.len() * 2 > whole_bytes {
        return Err("most rows changed");
    }
    Ok(HostDiff {
        text,
        added,
        changed,
        removed,
    })
}

#[cfg(test)]
#[path = "host_diff_tests.rs"]
mod tests;
