//! Port of v1 apps/server/src/screenCode/DesktopObserveDepth.ts @ 916b5ccc1b2: a large app window
//! read in parts the model chooses: a shallow map to a given depth, and one element's subtree from
//! the same read. Both work on the driver's raw tree text, the only place that still holds every
//! node and its nesting before display folds text rows together. Maps and sets keep JavaScript's
//! insertion order (Vecs). Proven against v1 by golden_tests.rs.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::tree_text::{JS_S, Listed, number, parse_tree, repeated_indexes, spans_lines};
use crate::cua::js::{is_js_space, js_trim, utf16_len};

/// The driver appends this note to a walk it cut short; it is not a tree line.
const PARTIAL_NOTE: &str = "PARTIAL TREE";

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static TREE_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^[{JS_S}]*- ")).expect("valid regex"));
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static NUMBERED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^[{JS_S}]*- \[([0-9]+)\] ")).expect("valid regex"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stripped {
    pub tree: String,
    pub cut: bool,
}

/// The raw tree without the driver's trailing partial-walk note, and whether one was there.
pub fn strip_partial_note(markdown: &str) -> Stripped {
    let lines: Vec<&str> = markdown.split('\n').collect();
    let at = (0..lines.len()).find(|&position| {
        let line = lines[position];
        line.contains(PARTIAL_NOTE)
            && !TREE_LINE.is_match(line)
            && lines[position..]
                .iter()
                .all(|rest| !TREE_LINE.is_match(rest))
    });
    match at {
        None => Stripped {
            tree: markdown.to_owned(),
            cut: false,
        },
        Some(at) => Stripped {
            tree: lines[..at].join("\n").trim_end_matches('\n').to_owned(),
            cut: true,
        },
    }
}

/// Why raw text cannot carry nesting for this read, or None when it can.
pub fn structure_problem(tree: &str, listed: &[Listed]) -> Option<&'static str> {
    if js_trim(tree).is_empty() {
        return Some("the read has no tree text");
    }
    if spans_lines(tree, listed) {
        return Some("some text in this window spans lines");
    }
    if !repeated_indexes(&parse_tree(tree)).is_empty() {
        return Some("this read repeats element numbers");
    }
    None
}

/// Only host-authored reasons cross the static app-error boundary.
pub fn public_structure_reason(problem: &str) -> &'static str {
    match problem {
        "the read has no tree text" => {
            "The read has no tree text, so its structure cannot be verified."
        }
        "some text in this window spans lines" => {
            "Some text spans lines, so the tree structure cannot be verified safely."
        }
        "this read repeats element numbers" => {
            "The read repeats element numbers, so the tree structure cannot be verified safely."
        }
        _ => "The read is a diff, so its full tree structure cannot be verified safely.",
    }
}

/// Each raw line's nesting level: how many lines above it are its ancestors.
fn levels(raw: &[&str]) -> Vec<usize> {
    let mut open: Vec<usize> = Vec::new();
    raw.iter()
        .map(|line| {
            let indent = utf16_len(line) - utf16_len(line.trim_start_matches(is_js_space));
            while open.last().is_some_and(|top| *top >= indent) {
                open.pop();
            }
            let level = open.len();
            open.push(indent);
            level
        })
        .collect()
}

fn index_of(line: &str) -> Option<usize> {
    NUMBERED
        .captures(line)
        .and_then(|m| m.get(1))
        .map(|m| number(m.as_str()))
}

fn non_blank(tree: &str) -> Vec<&str> {
    tree.split('\n')
        .filter(|line| !js_trim(line).is_empty())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToDepth {
    pub text: String,
    /// Children dropped under each numbered line, in insertion order.
    pub counts: Vec<(usize, usize)>,
    pub dropped: bool,
}

/// The raw tree to a depth below its root, and for each numbered line that lost children the
/// number of direct children dropped, as the driver returned them.
pub fn tree_to_depth(tree: &str, depth: usize) -> ToDepth {
    let raw = non_blank(tree);
    let level = levels(&raw);
    let mut kept: Vec<&str> = Vec::new();
    let mut counts: Vec<(usize, usize)> = Vec::new();
    let mut parents: Vec<Option<usize>> = Vec::new();
    for (position, line) in raw.iter().enumerate() {
        let here = level[position];
        parents.resize(here, None);
        // A child under an unnumbered kept row counts toward that row's nearest numbered ancestor.
        let parent = parents.iter().rev().find_map(|index| *index);
        if here <= depth {
            kept.push(line);
        } else if here == depth + 1
            && let Some(parent) = parent
        {
            match counts.iter_mut().find(|(index, _)| *index == parent) {
                Some((_, count)) => *count += 1,
                None => counts.push((parent, 1)),
            }
        }
        parents.push(index_of(line));
    }
    ToDepth {
        text: kept.join("\n"),
        counts,
        dropped: kept.len() < raw.len(),
    }
}

/// One numbered line's subtree with its ancestors as context, from the same raw tree.
pub fn tree_within(tree: &str, index: usize) -> Option<String> {
    let raw = non_blank(tree);
    let level = levels(&raw);
    let at = raw.iter().position(|line| index_of(line) == Some(index))?;
    if raw[at + 1..]
        .iter()
        .any(|line| index_of(line) == Some(index))
    {
        return None;
    }
    let own = level[at];
    let mut ancestors: Vec<&str> = Vec::new();
    let mut need = own;
    let mut position = at;
    while position > 0 && need > 0 {
        position -= 1;
        if level[position] < need {
            ancestors.insert(0, raw[position]);
            need = level[position];
        }
    }
    let mut end = at + 1;
    while end < raw.len() && level[end] > own {
        end += 1;
    }
    ancestors.extend_from_slice(&raw[at..end]);
    Some(ancestors.join("\n"))
}

/// The numbers a raw tree text shows, in insertion order.
pub fn numbers_in(tree: &str) -> Vec<usize> {
    let mut numbers = Vec::new();
    for index in tree.split('\n').filter_map(index_of) {
        if !numbers.contains(&index) {
            numbers.push(index);
        }
    }
    numbers
}

/// Shown text with each cut numbered line followed by how many children it lost.
pub fn with_child_counts(shown: &str, counts: &[(usize, usize)], or_more: bool) -> String {
    shown
        .split('\n')
        .map(|line| {
            let count = index_of(line)
                .and_then(|index| counts.iter().find(|(i, _)| *i == index).map(|(_, c)| *c));
            match count {
                None => line.to_owned(),
                Some(count) => {
                    format!("{line} (+{count}{})", if or_more { " or more" } else { "" })
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredDepthCut {
    pub text: String,
    pub counts: Vec<(usize, usize)>,
    pub kept_indices: Vec<usize>,
    pub dropped: bool,
}

fn entry_natural(value: Option<&Value>) -> Option<usize> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as usize)
}

fn entry_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn entry_parent(entry: &Map<String, Value>) -> Option<usize> {
    entry_natural(entry.get("parent_index").or_else(|| entry.get("parent")))
}

fn format_structured_line(entry: &Map<String, Value>, level: usize) -> String {
    let index = entry_natural(entry.get("element_index"));
    let label = entry_str(entry.get("label"));
    let value = entry_str(entry.get("value"));
    let quote = |t: &str| serde_json::Value::from(t).to_string();
    format!(
        "{}- {}{}{}{}",
        "  ".repeat(level.min(64)),
        index.map(|i| format!("[{i}] ")).unwrap_or_default(),
        entry_str(entry.get("role")).unwrap_or("unknown"),
        label.map(|l| format!(" {}", quote(l))).unwrap_or_default(),
        value
            .filter(|v| Some(*v) != label)
            .map(|v| format!(" = {}", quote(v)))
            .unwrap_or_default(),
    )
}

/// Computes each structured element's nesting depth from `parent_index`/`parent` or `depth`
/// metadata. Returns `None` when element numbers repeat, a parent cycle exists, or no usable
/// nesting metadata is present (`DF-304`).
fn structured_levels(elements: &[Map<String, Value>]) -> Option<Vec<usize>> {
    if elements.is_empty() {
        return None;
    }
    let mut by_index: HashMap<usize, usize> = HashMap::new();
    let mut has_parent_meta = false;
    let mut has_depth_meta = false;
    for (pos, entry) in elements.iter().enumerate() {
        if let Some(idx) = entry_natural(entry.get("element_index"))
            && by_index.insert(idx, pos).is_some()
        {
            return None;
        }
        if entry_parent(entry).is_some() {
            has_parent_meta = true;
        }
        if entry_natural(entry.get("depth")).is_some() {
            has_depth_meta = true;
        }
    }
    if !has_parent_meta && !has_depth_meta && elements.len() > 1 {
        return None;
    }
    let mut levels = Vec::with_capacity(elements.len());
    for entry in elements {
        if let Some(d) = entry_natural(entry.get("depth"))
            && !has_parent_meta
        {
            levels.push(d.min(64));
            continue;
        }
        let mut depth = 0usize;
        let mut cursor = entry_parent(entry);
        let mut seen = HashSet::new();
        if let Some(self_idx) = entry_natural(entry.get("element_index")) {
            seen.insert(self_idx);
        }
        let mut broken = false;
        while let Some(parent_idx) = cursor {
            if depth >= 64 || !seen.insert(parent_idx) {
                return None;
            }
            depth += 1;
            if let Some(&parent_pos) = by_index.get(&parent_idx) {
                cursor = entry_parent(&elements[parent_pos]);
            } else {
                broken = true;
                break;
            }
        }
        if broken {
            if let Some(d) = entry_natural(entry.get("depth")) {
                depth = d.min(64);
            } else {
                return None;
            }
        } else if depth == 0
            && entry_parent(entry).is_none()
            && let Some(d) = entry_natural(entry.get("depth"))
        {
            depth = d.min(64);
        }
        levels.push(depth);
    }
    Some(levels)
}

/// Whether `elements[]` carries consistent `depth`/`parent` metadata suitable for multiline-safe
/// structured slicing (`DF-304`).
pub fn can_slice_structured(elements: &[Map<String, Value>]) -> bool {
    structured_levels(elements).is_some()
}

/// Slices structured `elements[]` to `depth` below root, escaping multiline values safely so
/// windows whose text spans lines still support `observe({ depth })` (`DF-304`).
pub fn structured_tree_to_depth(
    elements: &[Map<String, Value>],
    depth: usize,
) -> Option<StructuredDepthCut> {
    let levels = structured_levels(elements)?;
    let mut kept_lines: Vec<String> = Vec::new();
    let mut kept_indices: Vec<usize> = Vec::new();
    let mut kept_set: HashSet<usize> = HashSet::new();
    let mut counts: Vec<(usize, usize)> = Vec::new();
    let mut parents: Vec<Option<usize>> = Vec::new();
    let mut by_index: HashMap<usize, usize> = HashMap::new();
    for (pos, entry) in elements.iter().enumerate() {
        if let Some(idx) = entry_natural(entry.get("element_index")) {
            by_index.insert(idx, pos);
        }
    }
    for (pos, entry) in elements.iter().enumerate() {
        let here = levels[pos];
        parents.resize(here, None);
        let idx = entry_natural(entry.get("element_index"));
        if here <= depth {
            kept_lines.push(format_structured_line(entry, here));
            if let Some(i) = idx {
                kept_indices.push(i);
                kept_set.insert(i);
            }
        } else if here == depth + 1 {
            // Walk parent_index to the nearest kept numbered ancestor if available, else stack.
            let mut ancestor = entry_parent(entry);
            let mut found = None;
            let mut hops = 0;
            while let Some(p) = ancestor {
                if kept_set.contains(&p) {
                    found = Some(p);
                    break;
                }
                hops += 1;
                if hops > 64 {
                    break;
                }
                ancestor = by_index.get(&p).and_then(|&pp| entry_parent(&elements[pp]));
            }
            let parent = found.or_else(|| parents.iter().rev().find_map(|i| *i));
            if let Some(parent) = parent {
                match counts.iter_mut().find(|(i, _)| *i == parent) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((parent, 1)),
                }
            }
        }
        parents.push(idx);
    }
    Some(StructuredDepthCut {
        text: kept_lines.join("\n"),
        counts,
        kept_indices,
        dropped: kept_lines.len() < elements.len(),
    })
}

/// Slices one element's subtree (with its ancestor chain as context) directly from structured
/// `elements[]` `depth`/`parent` metadata, escaping multiline text safely (`DF-304`).
pub fn structured_tree_within(
    elements: &[Map<String, Value>],
    index: usize,
) -> Option<(String, Vec<usize>)> {
    let levels = structured_levels(elements)?;
    let at = elements
        .iter()
        .position(|e| entry_natural(e.get("element_index")) == Some(index))?;
    if elements[at + 1..]
        .iter()
        .any(|e| entry_natural(e.get("element_index")) == Some(index))
    {
        return None;
    }
    let has_parent_meta = elements.iter().any(|e| entry_parent(e).is_some());
    let mut by_index: HashMap<usize, usize> = HashMap::new();
    for (pos, entry) in elements.iter().enumerate() {
        if let Some(idx) = entry_natural(entry.get("element_index")) {
            by_index.insert(idx, pos);
        }
    }
    let mut selected_positions: Vec<usize> = Vec::new();
    if has_parent_meta && (entry_parent(&elements[at]).is_some() || levels[at] == 0) {
        let mut ancestors = Vec::new();
        let mut cursor = entry_parent(&elements[at]);
        let mut seen = HashSet::from([index]);
        while let Some(p) = cursor {
            if !seen.insert(p) {
                break;
            }
            if let Some(&pos) = by_index.get(&p) {
                ancestors.push(pos);
                cursor = entry_parent(&elements[pos]);
            } else {
                break;
            }
        }
        ancestors.reverse();
        selected_positions.extend(ancestors);
        selected_positions.push(at);
        // Any element whose parent_index chain reaches `index` is a descendant.
        for (pos, entry) in elements.iter().enumerate() {
            if pos == at {
                continue;
            }
            let mut cursor = entry_parent(entry);
            let mut visited = HashSet::new();
            while let Some(p) = cursor {
                if p == index {
                    selected_positions.push(pos);
                    break;
                }
                if !visited.insert(p) {
                    break;
                }
                cursor = by_index.get(&p).and_then(|&pp| entry_parent(&elements[pp]));
            }
        }
    } else {
        let own = levels[at];
        let mut ancestors: Vec<usize> = Vec::new();
        let mut need = own;
        let mut pos = at;
        while pos > 0 && need > 0 {
            pos -= 1;
            if levels[pos] < need {
                ancestors.insert(0, pos);
                need = levels[pos];
            }
        }
        selected_positions.extend(ancestors);
        let mut end = at + 1;
        while end < elements.len() && levels[end] > own {
            end += 1;
        }
        selected_positions.extend(at..end);
    }
    let mut lines = Vec::with_capacity(selected_positions.len());
    let mut indices = Vec::new();
    for pos in selected_positions {
        lines.push(format_structured_line(&elements[pos], levels[pos]));
        if let Some(idx) = entry_natural(elements[pos].get("element_index"))
            && !indices.contains(&idx)
        {
            indices.push(idx);
        }
    }
    Some((lines.join("\n"), indices))
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::TREE_LINE);
        std::sync::LazyLock::force(&super::NUMBERED);
    }
}
