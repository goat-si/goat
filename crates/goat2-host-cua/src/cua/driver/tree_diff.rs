//! The released driver's tree difference: `get_window_state` with `diff_from_snapshot_id`.
//!
//! The answer holds the whole new tree as always and, beside it, `diff`: the snapshot it starts from, the
//! snapshot it leads to, how many lines stayed, and one operation per changed line (`update`, `add`,
//! `remove`). An added line names no position, so a difference can be checked against the tree but does not
//! replace it. When the driver cannot compare, it says why in `diff_fallback_reason`: `unknown_base`,
//! `scope_mismatch`, `max_chain_depth` (more than three differences in a row), `incomplete_snapshot`,
//! `duplicate_or_missing_refs`, `parent_reorder`, `op_budget_exceeded` or `high_churn`.
//!
//! The host adds two rules. A driver that does not advertise the parameter never gets it, because its
//! schema refuses unknown keys and the whole read would fail. And a difference that does not fit the
//! tree it came with is taken out, so nobody acts on it. Both leave the whole tree and a reason of the
//! host's own ([UNSUPPORTED], [UNVERIFIED]).

use std::collections::HashMap;

use serde_json::{Map, Value};

pub(super) const PARAM: &str = "diff_from_snapshot_id";
const DIFF: &str = "diff";
const REASON: &str = "diff_fallback_reason";
/// The driver does not take the parameter.
pub(super) const UNSUPPORTED: &str = "unsupported_driver";
/// The difference does not fit the tree it came with.
pub(super) const UNVERIFIED: &str = "unverified";
/// Differences in a row after which the driver sends a full read.
const MAX_CHAIN_DEPTH: u64 = 3;
/// Deepest indent written for a removed line, whose depth nothing confirms.
const MAX_DEPTH: usize = 1_000;
const SWITCH_ENV: &str = "CUA_DRIVER_AX_DSL_DIFF";

pub(super) fn switched_on() -> bool {
    !std::env::var(SWITCH_ENV).is_ok_and(|v| v.trim() == "0")
}

#[derive(Debug, serde::Deserialize)]
struct TreeDiff {
    base_snapshot_id: String,
    snapshot_id: String,
    chain_depth: u64,
    unchanged_count: usize,
    ops: Vec<LineOp>,
}

/// One changed line of the tree. `line` is the text without its indent, two spaces per `depth`. The driver
/// also gives `ref_id`, the element's index, which the line shows as well.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum LineOp {
    Update { depth: usize, line: String },
    Add { depth: usize, line: String },
    Remove { depth: usize, line: String },
}

/// The operations as the driver writes them for a reader, one per line. The host writes this itself, so
/// the text always says what was checked. Only a removed line cannot be checked, as the new tree
/// does not have it.
fn rendered(diff: &TreeDiff) -> String {
    if diff.ops.is_empty() {
        return format!("no change since {}", diff.base_snapshot_id);
    }
    let lines = diff.ops.iter().map(|op| {
        let (sign, depth, line) = match op {
            LineOp::Update { depth, line } => ('~', depth, line),
            LineOp::Add { depth, line } => ('+', depth, line),
            LineOp::Remove { depth, line } => ('-', depth, line),
        };
        format!("{sign} {}{line}", "  ".repeat((*depth).min(MAX_DEPTH)))
    });
    lines.collect::<Vec<_>>().join(
        "
",
    )
}

/// Whether the difference leads from the snapshot asked for to this tree.
fn fits(diff: &TreeDiff, asked: &str, snapshot: &str, tree: &str) -> bool {
    if diff.base_snapshot_id != asked
        || diff.snapshot_id != snapshot
        || !(1..=MAX_CHAIN_DEPTH).contains(&diff.chain_depth)
    {
        return false;
    }
    let mut lines: HashMap<&str, usize> = HashMap::new();
    let mut total = 0usize;
    for line in tree.lines().filter(|line| !line.is_empty()) {
        *lines.entry(line).or_default() += 1;
        total += 1;
    }
    let mut written = 0usize;
    for op in &diff.ops {
        let (LineOp::Update { depth, line } | LineOp::Add { depth, line }) = op else {
            continue;
        };
        let found = lines.iter_mut().find(|(shown, left)| {
            let text = shown.trim_start_matches(' ');
            **left > 0 && text == line && Some(shown.len() - text.len()) == depth.checked_mul(2)
        });
        let Some((_, left)) = found else {
            return false;
        };
        *left -= 1;
        written += 1;
    }
    diff.unchanged_count.checked_add(written) == Some(total)
}

/// Takes a difference out of the state unless it fits, and names the reason.
pub(super) fn check(request: &Map<String, Value>, state: &mut Map<String, Value>) {
    let Some(diff) = state.get(DIFF) else {
        return;
    };
    let text = |map: &Map<String, Value>, key: &str| {
        map.get(key).and_then(Value::as_str).map(str::to_owned)
    };
    let fit = <TreeDiff as serde::Deserialize>::deserialize(diff)
        .ok()
        .zip(text(request, PARAM))
        .zip(text(state, "snapshot_id"))
        .zip(text(state, "tree_markdown"))
        .filter(|(((diff, asked), snapshot), tree)| fits(diff, asked, snapshot, tree))
        .map(|(((diff, _), _), _)| rendered(&diff));
    match (fit, state.get_mut(DIFF).and_then(Value::as_object_mut)) {
        (Some(text), Some(diff)) => {
            diff.insert("rendered".into(), Value::from(text));
        }
        _ => refuse(state, UNVERIFIED),
    }
}

pub(super) fn refuse(state: &mut Map<String, Value>, reason: &str) {
    state.remove(DIFF);
    state.insert(REASON.into(), Value::from(reason));
}

#[cfg(test)]
#[path = "tree_diff_tests.rs"]
mod tests;
