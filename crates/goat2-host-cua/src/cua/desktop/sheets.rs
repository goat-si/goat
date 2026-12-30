//! Port of the pure sheet half of v1 apps/server/src/screenCode/DesktopInputPlan.ts @ 916b5ccc1b2:
//! Go to Folder's path field and sheet named by their ids (normalizeSheetState), whether a read
//! holds a sheet, and which window a Go to Folder input opened. The reads that follow a sheet
//! (beginObservedSheet, resolveObservedSheet, sheetReturnTarget) call the driver and live with the
//! engine; commitObservedSheet is the engine's binding update.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::tree_text::{JS_S, Listed, number, spans_lines};
use super::windows::WindowEntry;

const SHEET_IDS: [&str; 2] = ["PathTextField", "GoToWindow"];
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static LINE_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^[{JS_S}]*(?:- )?\[([0-9]+)\] ([A-Za-z0-9_]+)")).expect("valid regex")
});
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static TREE_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^[{JS_S}]\[id=(PathTextField|GoToWindow)[{JS_S}\]]"
    ))
    .expect("valid regex")
});

fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn natural(value: Option<&Value>) -> Option<usize> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as usize)
}
/// AppKit gives these ids to its own panels. Another system's app can use the same words.
fn sheet_id(entry: &Map<String, Value>) -> Option<&'static str> {
    let id = entry.get("identifier")?.as_str()?;
    if !string(entry.get("role"))?.starts_with("AX") {
        return None;
    }
    SHEET_IDS.iter().copied().find(|s| *s == id)
}

struct LineAt {
    line: usize,
    /// Byte offset in the line where the rest after the head starts.
    rest_at: usize,
    role: String,
}

/// Every numbered tree line by element index. All lines of a number count, so text that writes a
/// second line for it makes that number ambiguous.
fn sheet_lines(markdown: &str) -> (Vec<String>, HashMap<usize, Vec<LineAt>>) {
    let lines: Vec<String> = markdown.split('\n').map(str::to_owned).collect();
    let mut found: HashMap<usize, Vec<LineAt>> = HashMap::new();
    for (line, text) in lines.iter().enumerate() {
        let Some(head) = LINE_HEAD.captures(text) else {
            continue;
        };
        let (Some(digits), Some(role)) = (head.get(1), head.get(2)) else {
            continue;
        };
        found
            .entry(number(digits.as_str()))
            .or_default()
            .push(LineAt {
                line,
                rest_at: head.get_match().end(),
                role: role.as_str().to_owned(),
            });
    }
    (lines, found)
}

struct TreeId {
    id: Option<&'static str>,
    /// Byte length of what the line shows before the id.
    shown_len: usize,
}

/// The id written right after what the element list says the line shows, and that prefix's
/// length. The driver writes text unescaped, so an id inside a label or value never counts, and a
/// second line for the same index (text posing as one) makes the answer unknown.
fn tree_id_of(
    lines: &[String],
    candidates: Option<&Vec<LineAt>>,
    entry: &Map<String, Value>,
) -> Option<TreeId> {
    let only = match candidates.map(Vec::as_slice) {
        Some([only]) => only,
        _ => return None,
    };
    if Some(only.role.as_str()) != string(entry.get("role")) {
        return None;
    }
    let rest = &lines[only.line][only.rest_at..];
    let label = entry.get("label").and_then(Value::as_str);
    let value = entry.get("value").and_then(Value::as_str);
    let mut shown: Vec<String> = Vec::new();
    if let (Some(label), Some(value)) = (label, value) {
        shown.push(format!(" \"{label}\" = \"{value}\""));
    }
    if let Some(label) = label {
        shown.push(format!(" \"{label}\""));
        shown.push(format!(" ({label})"));
    }
    if let Some(value) = value {
        shown.push(format!(" = \"{value}\""));
    }
    shown.push(String::new());
    for words in shown {
        let Some(after) = rest.strip_prefix(words.as_str()) else {
            continue;
        };
        if !after.is_empty() && !after.starts_with(' ') {
            continue;
        }
        let id = TREE_ID
            .captures(after)
            .and_then(|c| c.get(1))
            .and_then(|m| SHEET_IDS.iter().copied().find(|s| *s == m.as_str()));
        return Some(TreeId {
            id,
            shown_len: words.len(),
        });
    }
    None
}

fn quote(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// Names Go to Folder's path field and sheet by their ids when the driver labels them with their
/// own value or nothing, in the element list and on their tree line, before rows, queries and the
/// interactive filter read them. Only labels change; the guards never read them. A
/// driver-filtered read (filtered) can drop an element's own line and keep one text wrote.
pub fn normalize_sheet_state(state: &Map<String, Value>, filtered: bool) -> Map<String, Value> {
    let Some(items) = state.get("elements").and_then(Value::as_array) else {
        return state.clone();
    };
    let markdown = state
        .get("tree_markdown")
        .and_then(Value::as_str)
        .unwrap_or("");
    let structured = items.iter().any(|item| {
        item.as_object().is_some_and(|entry| {
            natural(entry.get("element_index")).is_some() && sheet_id(entry).is_some()
        })
    });
    if !structured
        && !markdown.contains("[id=PathTextField")
        && !markdown.contains("[id=GoToWindow")
    {
        return state.clone();
    }
    // Text that spans lines can pose as any tree line, so then only structured ids count.
    let listed: Vec<Listed> = items
        .iter()
        .filter_map(|item| {
            let entry = item.as_object()?;
            Some(Listed {
                index: natural(entry.get("element_index"))?,
                role: string(entry.get("role")).unwrap_or("").to_owned(),
                label: entry
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                value: entry
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    let trust_lines = !filtered && !spans_lines(markdown, &listed);
    let (mut lines, found) = sheet_lines(markdown);
    let mut changed = false;
    let elements: Vec<Value> = items
        .iter()
        .map(|item| {
            let Some(entry) = item.as_object() else {
                return item.clone();
            };
            let Some(index) = natural(entry.get("element_index")) else {
                return item.clone();
            };
            let candidates = found.get(&index);
            let on_line = if trust_lines {
                tree_id_of(&lines, candidates, entry)
            } else {
                None
            };
            let Some(name) = sheet_id(entry).or(on_line.as_ref().and_then(|t| t.id)) else {
                return item.clone();
            };
            let label = entry.get("label").and_then(Value::as_str).unwrap_or("");
            let value = entry.get("value").and_then(Value::as_str);
            if !label.is_empty() && Some(label) != value {
                return item.clone();
            }
            changed = true;
            // A structured id renames its sole line even when lines are not trusted for ids, so the
            // shown tree keeps that line's number; a filtered read may hold only a line text wrote.
            let fallback = if on_line.is_none() && !filtered && sheet_id(entry).is_some() {
                tree_id_of(&lines, candidates, entry)
            } else {
                None
            };
            // A value the line cannot show whole (one with a newline) leaves the line as written.
            let shape = on_line.or(match fallback {
                Some(TreeId { shown_len: 0, .. }) if value.is_some() => None,
                other => other,
            });
            // Rewrite the line only where the shown text is known, so the metadata after it stays.
            if let (Some([at]), Some(shape)) = (candidates.map(Vec::as_slice), shape) {
                let text = &lines[at.line];
                let head = &text[..at.rest_at];
                let rest = &text[at.rest_at..];
                let shown = value
                    .map(|v| format!(" = {}", quote(v)))
                    .unwrap_or_default();
                let rewritten =
                    format!("{head} {}{shown}{}", quote(name), &rest[shape.shown_len..]);
                lines[at.line] = rewritten;
            }
            let mut entry = entry.clone();
            entry.insert("label".into(), Value::String(name.to_owned()));
            Value::Object(entry)
        })
        .collect();
    if !changed {
        return state.clone();
    }
    let mut out = state.clone();
    out.insert("elements".into(), Value::Array(elements));
    out.insert("tree_markdown".into(), Value::String(lines.join("\n")));
    out
}

/// Whether a read holds a sheet: an AXSheet element or one of Go to Folder's ids.
pub fn has_sheet(state: &Map<String, Value>) -> bool {
    state
        .get("elements")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .any(|item| {
            item.as_object().is_some_and(|entry| {
                entry.get("role").and_then(Value::as_str) == Some("AXSheet")
                    || sheet_id(entry).is_some()
            })
        })
}

/// The window a Go to Folder input opened, when its own windows before and after name one: the
/// windows it opened and the one picked.
pub fn pick_opened_sheet<'a>(
    before: &[WindowEntry],
    after: &'a [WindowEntry],
    from: u64,
) -> (Vec<&'a WindowEntry>, Option<&'a WindowEntry>) {
    let opened: Vec<&WindowEntry> = after
        .iter()
        .filter(|w| {
            !before.iter().any(|b| b.window_id == w.window_id)
                && w.is_on_screen
                && w.window_id != from
        })
        .collect();
    let goto: Vec<&WindowEntry> = opened.iter().copied().filter(|w| w.goto_sheet).collect();
    let sheets: Vec<&WindowEntry> = opened
        .iter()
        .copied()
        .filter(|w| w.sheet && w.sheet_of.is_none_or(|s| s == from))
        .collect();
    let only = if opened.len() == 1 {
        Some(opened[0])
    } else {
        None
    };
    let pick = if goto.len() == 1 {
        Some(goto[0])
    } else if goto.is_empty() && sheets.len() == 1 {
        Some(sheets[0])
    } else if goto.is_empty() && sheets.is_empty() {
        only.filter(|w| w.panel_candidate && w.title.is_empty())
    } else {
        None
    };
    (opened, pick)
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::LINE_HEAD);
        std::sync::LazyLock::force(&super::TREE_ID);
    }
}
