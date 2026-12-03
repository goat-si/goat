//! Port of v1 apps/server/src/screenCode/DesktopObserveDepth.ts @ 916b5ccc1b2: a large app window
//! read in parts the model chooses: a shallow map to a given depth, and one element's subtree from
//! the same read. Both work on the driver's raw tree text, the only place that still holds every
//! node and its nesting before display folds text rows together. Maps and sets keep JavaScript's
//! insertion order (Vecs). Proven against v1 by golden_tests.rs.

use std::sync::LazyLock;

use regex::Regex;

use super::tree_text::{JS_S, Listed, number, parse_tree, repeated_indexes, spans_lines};
use crate::cua::js::{is_js_space, js_trim, utf16_len};

/// The driver appends this note to a walk it cut short; it is not a tree line.
const PARTIAL_NOTE: &str = "PARTIAL TREE";

static TREE_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^[{JS_S}]*- ")).expect("valid regex"));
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
