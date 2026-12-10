//! Port of v1 apps/server/src/screenCode/DesktopTreeState.ts @ 916b5ccc1b2: a desktop read's rows
//! and shown text, parsed from the driver's state. Proven against v1 by golden_tests.rs.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::observe_read::{
    DesktopQuery, DesktopRow, Entry, desktop_rows, matches_query, shown_tree, tree_of,
};
use super::tree_text::{
    JS_DOT, JS_S, clean_action_text, is_interactive, js_index, keep_tree_lines, number,
};
use crate::cua::js::is_js_space;

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn natural(value: Option<&Value>) -> Option<usize> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as usize)
}

pub const NAMED_BY_TEXT_ROLES: [&str; 3] = ["AXRow", "AXCell", "AXOutlineRow"];

/// Whether the tree text can name an element: desktop_rows names only a listed element without a
/// label, from text under a row or cell line. Otherwise the text adds nothing to the rows.
pub fn can_lift_names_from_tree(elements: &[Entry], markdown: &str) -> bool {
    NAMED_BY_TEXT_ROLES
        .iter()
        .any(|role| markdown.contains(role))
        && elements.iter().any(|entry| {
            string(entry.get("element_token")).is_some()
                && natural(entry.get("element_index")).is_some()
                && string(entry.get("label")).is_none()
        })
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static NUMBERED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^- \[([0-9]+)\] ").expect("valid regex"));
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static UNNUMBERED_TEXT_AT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^[{JS_S}]*- AXStaticText")).expect("valid regex"));
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static DIFF_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:[{JS_S}]*- |[~+] )\[([0-9]+)\] ({JS_DOT}*)$")).expect("valid regex")
});

/// /^\s*- AXStaticText/m: tried at each JavaScript line start.
fn has_unnumbered_text(markdown: &str) -> bool {
    std::iter::once(0)
        .chain(
            markdown
                .char_indices()
                .filter(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                .map(|(at, c)| at + c.len_utf8()),
        )
        .any(|at| UNNUMBERED_TEXT_AT.is_match(&markdown[at..]))
}

/// shown_tree in one pass for the common case: no text line to pair, and every numbered line
/// shows its listed element as the driver writes it. Anything else goes through shown_tree.
pub fn fast_shown_tree(markdown: &str, elements: Option<&[Entry]>, filtered: bool) -> String {
    let slow = || shown_tree(markdown, if filtered { None } else { elements });
    if has_unnumbered_text(markdown) {
        return slow();
    }
    if !filtered && let Some(elements) = elements {
        // Each listed element's line head, normalized as listed_of and verified_indexes read them.
        let mut heads: HashMap<usize, String> = HashMap::new();
        for entry in elements {
            let Some(index) = natural(entry.get("element_index")) else {
                continue;
            };
            let label = entry.get("label").and_then(Value::as_str);
            let value = entry.get("value").and_then(Value::as_str);
            let unsafe_extra = entry
                .get("description")
                .into_iter()
                .chain(
                    entry
                        .get("actions")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .any(|v| {
                    v.as_str()
                        .is_some_and(|s| s.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
                });
            if heads.contains_key(&index)
                || unsafe_extra
                || label == Some("")
                || format!("{}{}", label.unwrap_or(""), value.unwrap_or(""))
                    .contains(['\r', '\n', '\u{2028}', '\u{2029}'])
            {
                return slow();
            }
            let role = string(entry.get("role")).unwrap_or("");
            heads.insert(
                index,
                format!(
                    "- [{}] {role}{}",
                    js_index(index),
                    label.map(|l| format!(" \"{l}\"")).unwrap_or_default()
                ),
            );
        }
        let mut seen = HashSet::new();
        for raw in markdown.split('\n') {
            let line = raw.trim_start_matches(is_js_space);
            let Some(digits) = NUMBERED.captures(line).and_then(|c| c.get(1)) else {
                continue;
            };
            let index = number(digits.as_str());
            let Some(head) = heads.get(&index) else {
                return slow();
            };
            let Some(after) = line.strip_prefix(head.as_str()) else {
                return slow();
            };
            if seen.contains(&index) || !(after.is_empty() || after.starts_with(' ')) {
                return slow();
            }
            seen.insert(index);
        }
    }
    if markdown.contains("name:") {
        clean_action_text(markdown)
    } else {
        markdown.to_owned()
    }
}

/// A read's elements, rows, the ones shown and their text, from the driver's state.
#[derive(Debug, Clone, PartialEq)]
pub struct DesktopTreeState {
    pub elements: Vec<Entry>,
    pub markdown: String,
    pub rows: Vec<DesktopRow>,
    pub shown: Vec<DesktopRow>,
    pub shown_text: String,
}

fn breaks_line(text: &str) -> bool {
    text.contains(['\r', '\n', '\u{2028}', '\u{2029}'])
}

/// Parses desktop tree state, with `trust_markdown_numbers = true` when `tree_markdown` was
/// already rebuilt safely from structured `elements[]` (e.g., multiline `depth`/`within` slicing
/// where element values were JSON-escaped onto single lines).
pub fn parse_desktop_tree_state_structured(
    state: &Map<String, Value>,
    filtered: bool,
    query: Option<&DesktopQuery>,
    interactive: bool,
    trust_markdown_numbers: bool,
) -> DesktopTreeState {
    let elements: Vec<Entry> = state
        .get("elements")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_object)
        .cloned()
        .collect();
    let markdown = if trust_markdown_numbers {
        state
            .get("tree_markdown")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    } else {
        tree_of(state, &elements, filtered)
    };
    let source = string(state.get("tree_diff"))
        .or_else(|| string(state.get("tree_markdown")))
        .unwrap_or("");
    let mut lines: HashMap<usize, Vec<&str>> = HashMap::new();
    for line in source.split('\n') {
        let Some(found) = DIFF_LINE.captures(line) else {
            continue;
        };
        let (Some(digits), Some(content)) = (found.get(1), found.get(2)) else {
            continue;
        };
        lines
            .entry(number(digits.as_str()))
            .or_default()
            .push(content.as_str());
    }
    let mut entries: HashMap<usize, Vec<&Entry>> = HashMap::new();
    for entry in &elements {
        if let Some(index) = natural(entry.get("element_index")) {
            entries.entry(index).or_default().push(entry);
        }
    }
    let safe_text = elements.iter().all(|entry| {
        let actions = entry
            .get("actions")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        [
            entry.get("label"),
            entry.get("value"),
            entry.get("description"),
        ]
        .into_iter()
        .flatten()
        .chain(actions)
        .all(|value| value.as_str().is_none_or(|s| !breaks_line(s)))
    });
    let lift_from = if !trust_markdown_numbers && can_lift_names_from_tree(&elements, &markdown) {
        markdown.as_str()
    } else {
        ""
    };
    let rows: Vec<DesktopRow> = desktop_rows(&elements, lift_from)
        .into_iter()
        .map(|row| {
            let Some(index) = row.index else {
                return row;
            };
            if !safe_text
                || row.name.is_empty()
                || row.lifted
                || row.text.as_deref() == Some(row.name.as_str())
                || row.name.contains(['"', '\r', '\n'])
            {
                return row;
            }
            let Some(&[entry]) = entries.get(&index).map(Vec::as_slice) else {
                return row;
            };
            if entry.get("description").and_then(Value::as_str) == Some(row.name.as_str())
                || entry
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t != row.name)
            {
                return row;
            }
            let head = format!("{} \"{}\"", row.role, row.name);
            let titled = matches!(lines.get(&index).map(Vec::as_slice), Some(&[content])
            if content.strip_prefix(head.as_str()).is_some_and(|after| {
                after.chars().next().is_none_or(is_js_space)
            }));
            if titled {
                DesktopRow {
                    pairing_title: Some(row.name.clone()),
                    ..row
                }
            } else {
                row
            }
        })
        .collect();
    let shown: Vec<DesktopRow> = match query {
        Some(query) => rows
            .iter()
            .filter(|row| matches_query(row, query))
            .cloned()
            .collect(),
        None if interactive => rows
            .iter()
            .filter(|row| is_interactive(&row.role, &row.name, row.actions.as_deref()))
            .cloned()
            .collect(),
        None => rows.clone(),
    };
    let skip_verify = filtered || trust_markdown_numbers;
    let tree_text = fast_shown_tree(
        &markdown,
        if skip_verify { None } else { Some(&elements) },
        skip_verify,
    );
    let shown_text = if query.is_some() || interactive {
        let keep: HashSet<usize> = shown.iter().filter_map(|row| row.index).collect();
        keep_tree_lines(&tree_text, &keep)
    } else {
        tree_text
    };
    DesktopTreeState {
        elements,
        markdown,
        rows,
        shown,
        shown_text,
    }
}

pub fn parse_desktop_tree_state(
    state: &Map<String, Value>,
    filtered: bool,
    query: Option<&DesktopQuery>,
    interactive: bool,
) -> DesktopTreeState {
    parse_desktop_tree_state_structured(state, filtered, query, interactive, false)
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::NUMBERED);
        std::sync::LazyLock::force(&super::UNNUMBERED_TEXT_AT);
        std::sync::LazyLock::force(&super::DIFF_LINE);
    }
}
