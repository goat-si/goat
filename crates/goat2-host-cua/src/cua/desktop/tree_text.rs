//! Port of v1 apps/server/src/screenCode/DesktopTreeText.ts @ 916b5ccc1b2: what the desktop
//! driver's indexed tree text says beyond its element list: names written under unnamed rows and
//! cells, and which numbered lines verifiably show their element. The driver writes this text
//! unescaped, so nothing here outranks the element list.
//!
//! JavaScript regex semantics are kept by hand: \s is JavaScript's set (JS_S), \w and \d are ASCII,
//! '.' stops at \r, \u2028 and \u2029 as well as \n, and the m flag's ^ also follows those.
//! Sets and maps keep JavaScript's insertion order (returned as Vecs). Indexes are read the way
//! Number() reads them (rounded past 2^53; saturating at u64::MAX, which JavaScript would not).
//! Proven against v1 itself by golden_tests.rs.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::cua::js::{is_js_space, js_trim, utf16_len, utf16_prefix};

/// JavaScript's \s as a regex class body.
pub const JS_S: &str =
    r"\t\n\x0B\x0C\r \xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// JavaScript's '.' (without the s flag) as a class.
pub const JS_DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeLine {
    pub depth: usize,
    pub index: Option<usize>,
    pub role: String,
    /// The quoted title or value a display-only line shows.
    pub words: Option<String>,
}

// "- [12] AXRow \"title\" = \"value\" (description) [id=… actions=[…]]"; unnumbered lines lack [n].
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
pub static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^([{JS_S}]*)- (?:\[([0-9]+)\] )?([A-Za-z0-9_]+)({JS_DOT}*)$"
    ))
    .expect("valid regex")
});
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"^[{JS_S}]*(?:"((?:[^"\\]|\\{JS_DOT})*)")?(?:[{JS_S}]*=[{JS_S}]*"((?:[^"\\]|\\{JS_DOT})*)")?"#
    ))
    .expect("valid regex")
});
/// Containers the driver leaves unnamed whose name is the text written in them.
const NAMED_BY_TEXT: &[&str] = &["AXRow", "AXCell", "AXOutlineRow"];
const TEXT_ROLES: &[&str] = &["AXStaticText", "AXHeading"];

fn unquote(value: &str) -> String {
    // JSON.parse of a quoted string; a lone surrogate escape fails here where JavaScript would
    // keep the half, and the raw text is kept as for any other parse failure.
    serde_json::from_str::<String>(&format!("\"{value}\"")).unwrap_or_else(|_| value.to_owned())
}

/// Number(digits) as an index.
pub fn number(digits: &str) -> usize {
    digits
        .parse::<f64>()
        .map_or(usize::MAX, |n| n as u64 as usize)
}

/// String(number) for an index, as a template literal prints it (exponent-free above 2^53 too).
pub fn js_index(index: usize) -> String {
    format!("{}", index as f64)
}

pub fn parse_tree(markdown: &str) -> Vec<TreeLine> {
    markdown
        .split('\n')
        .filter_map(|line| {
            let parsed = LINE.captures(line)?;
            let indent = parsed.get(1).map_or("", |m| m.as_str());
            let rest = parsed.get(4).map_or("", |m| m.as_str());
            let quoted = QUOTED.captures(rest);
            let raw = quoted.as_ref().and_then(|q| q.get(2).or_else(|| q.get(1)));
            Some(TreeLine {
                depth: utf16_len(indent),
                role: parsed.get(3).map_or("", |m| m.as_str()).to_owned(),
                index: parsed.get(2).map(|m| number(m.as_str())),
                words: raw.map(|raw| js_trim(&unquote(raw.as_str())).to_owned()),
            })
        })
        .collect()
}

/// The numbered ancestor of each line, by position.
fn owners(lines: &[TreeLine]) -> Vec<Option<usize>> {
    let mut owner = Vec::with_capacity(lines.len());
    let mut open: Vec<(usize, Option<usize>)> = Vec::new();
    for line in lines {
        while open.last().is_some_and(|(depth, _)| *depth >= line.depth) {
            open.pop();
        }
        owner.push(open.iter().rev().find_map(|(_, index)| *index));
        open.push((line.depth, line.index));
    }
    owner
}

/// Names for unnamed rows and cells: the first display-only text written under them, taken by the
/// nearest numbered ancestor only, so a name never comes from (or passes through) a numbered child.
/// In insertion order, as v1's Map.
pub fn names_from_tree(lines: &[TreeLine]) -> Vec<(usize, String)> {
    let mut names: Vec<(usize, String)> = Vec::new();
    let owner = owners(lines);
    let mut role_of: HashMap<usize, &str> = HashMap::new();
    for line in lines {
        if let Some(index) = line.index {
            role_of.insert(index, &line.role);
        }
    }
    for (position, line) in lines.iter().enumerate() {
        let Some(words) = line.words.as_deref().filter(|w| !w.is_empty()) else {
            continue;
        };
        if line.index.is_some() || !TEXT_ROLES.contains(&line.role.as_str()) {
            continue;
        }
        let Some(index) = owner[position] else {
            continue;
        };
        if names.iter().any(|(i, _)| *i == index)
            || !NAMED_BY_TEXT.contains(&role_of.get(&index).copied().unwrap_or(""))
        {
            continue;
        }
        names.push((index, utf16_prefix(words, 1024).to_owned()));
    }
    names
}

/// Indexes written on more than one line: text inside a title or value wrote the others.
pub fn repeated_indexes(lines: &[TreeLine]) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut repeated = Vec::new();
    for index in lines.iter().filter_map(|line| line.index) {
        if !seen.insert(index) && !repeated.contains(&index) {
            repeated.push(index);
        }
    }
    repeated
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub index: usize,
    pub role: String,
    pub label: Option<String>,
    pub value: Option<String>,
}

/// One match of a two-group /^(…)\[(\d+)\] /gm marker: where it starts and ends, its first group
/// (the head) and its digits.
pub struct Marker<'a> {
    pub start: usize,
    pub end: usize,
    pub head: &'a str,
    pub digits: &'a str,
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static MARKER_AT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^([{JS_S}]*- )\[([0-9]+)\] ")).expect("valid regex"));

/// markdown.matchAll(NUMBERED_MARKER): with the m flag, ^ is the text's start or follows \n, \r,
/// \u2028 or \u2029; a match's \s* may run over line breaks, and the scan goes on after it.
fn numbered_markers(markdown: &str) -> Vec<Marker<'_>> {
    line_start_markers(markdown, &MARKER_AT)
}

/// All matches of an m-flag marker regex, given anchored with a leading ^ and two groups: tried
/// at each JavaScript line start at or after the end of the previous match.
pub fn line_start_markers<'a>(markdown: &'a str, marker_at: &Regex) -> Vec<Marker<'a>> {
    let mut markers = Vec::new();
    let mut from = 0;
    let mut starts = std::iter::once(0).chain(
        markdown
            .char_indices()
            .filter(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            .map(|(at, c)| at + c.len_utf8()),
    );
    for at in starts.by_ref() {
        if at < from {
            continue;
        }
        let Some(found) = marker_at.captures(&markdown[at..]) else {
            continue;
        };
        let whole = found.get_match();
        markers.push(Marker {
            start: at,
            end: at + whole.end(),
            head: found.get(1).map_or("", |m| m.as_str()),
            digits: found.get(2).map_or("", |m| m.as_str()),
        });
        from = at + whole.end();
    }
    markers
}

/// Indexes with one numbered line whose text, read on past line breaks, starts as the driver writes
/// that element from its listed role, label and value. The driver writes text unescaped, so any
/// other line for an index may be text posing as it. Lines are found as unmark_unverified finds them.
fn verified_indexes(markdown: &str, entries: &[Listed]) -> HashSet<usize> {
    let mut by_index: HashMap<usize, Vec<usize>> = HashMap::new();
    for marker in numbered_markers(markdown) {
        let index = number(marker.digits);
        let start = marker.start + marker.head.len() - "- ".len();
        by_index.entry(index).or_default().push(start);
    }
    let mut entry_counts = HashMap::new();
    let multiline = entries.iter().any(|entry| {
        [entry.label.as_deref(), entry.value.as_deref()]
            .into_iter()
            .flatten()
            .any(|text| text.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
    });
    for entry in entries {
        *entry_counts.entry(entry.index).or_insert(0usize) += 1;
    }
    let mut verified = HashSet::new();
    for entry in entries {
        if entry_counts.get(&entry.index) != Some(&1)
            || (multiline
                && entry.label.as_deref() == Some("")
                && NAMED_BY_TEXT.contains(&entry.role.as_str()))
        {
            continue;
        }
        let Some(&[start]) = by_index.get(&entry.index).map(Vec::as_slice) else {
            continue;
        };
        let shown: Vec<String> = match entry
            .label
            .as_deref()
            .filter(|label| !label.is_empty() || !NAMED_BY_TEXT.contains(&entry.role.as_str()))
        {
            None => vec![String::new()],
            Some(label) => {
                let mut shown = vec![format!(" \"{label}\"")];
                if let Some(value) = &entry.value {
                    shown.push(format!(" = \"{value}\" ({label})"));
                }
                shown.push(format!(" ({label})"));
                shown.push(format!(" = \"{label}\""));
                shown.push(format!(" [id={label}"));
                shown
            }
        };
        let matched = shown.iter().any(|words| {
            let head = format!("- [{}] {}{}", js_index(entry.index), entry.role, words);
            let Some(after) = markdown[start..].strip_prefix(head.as_str()) else {
                return false;
            };
            // /^[ \r\n\u2028\u2029]?$/ on the one character after the head (none at the end).
            let next = after.chars().next();
            if entry.label.as_deref() == Some("")
                && words.is_empty()
                && !(after.is_empty()
                    || after.starts_with('\n')
                    || after.starts_with('\r')
                    || after.starts_with(" ["))
            {
                return false;
            }
            next.is_none_or(|c| matches!(c, ' ' | '\r' | '\n' | '\u{2028}' | '\u{2029}'))
                || words.starts_with(" [id=")
        });
        if matched {
            verified.insert(entry.index);
        }
    }
    verified
}

/// The tree text with the number taken off every line that does not verifiably show its element.
pub fn unmark_unverified(markdown: &str, entries: &[Listed]) -> String {
    let verified = verified_indexes(markdown, entries);
    let mut out = String::with_capacity(markdown.len());
    let mut copied = 0;
    for marker in numbered_markers(markdown) {
        out.push_str(&markdown[copied..marker.start]);
        if verified.contains(&number(marker.digits)) {
            out.push_str(&markdown[marker.start..marker.end]);
        } else {
            out.push_str(marker.head);
        }
        copied = marker.end;
    }
    out.push_str(&markdown[copied..]);
    out
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static TITLE_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ *- \[([0-9]+)\] ").expect("valid regex"));

/// Indexes whose one line in the driver's own tree text opens with their label as a quoted title.
/// The driver writes a value only after " = " and escapes line breaks, so a value can neither make
/// its element look titled nor start a line; GOAT's rebuilt tree for a filtered read never counts.
pub fn titled_indexes(driver_tree: &str, entries: &[Listed]) -> Vec<usize> {
    let mut lines: HashMap<usize, Vec<&str>> = HashMap::new();
    for line in driver_tree.split('\n') {
        let Some(marker) = TITLE_MARKER.captures(line) else {
            continue;
        };
        let index = number(marker.get(1).map_or("", |m| m.as_str()));
        lines
            .entry(index)
            .or_default()
            .push(line.trim_start_matches(is_js_space));
    }
    let mut titled = Vec::new();
    for entry in entries {
        let Some(label) = entry.label.as_deref().filter(|l| !l.is_empty()) else {
            continue;
        };
        let Some(&[line]) = lines.get(&entry.index).map(Vec::as_slice) else {
            continue;
        };
        let head = format!("- [{}] {} \"{label}\"", js_index(entry.index), entry.role);
        if let Some(after) = line.strip_prefix(head.as_str())
            && (after.is_empty() || after.starts_with(' '))
            && !titled.contains(&entry.index)
        {
            titled.push(entry.index);
        }
    }
    titled
}

/// Whether some string in the read spans lines: a listed label or value with a line break, a line
/// that is not a tree line, or one with an unpaired quote. Text lines are then not trusted to name.
pub fn spans_lines(markdown: &str, entries: &[Listed]) -> bool {
    entries.iter().any(|entry| {
        let text = format!(
            "{}{}",
            entry.label.as_deref().unwrap_or(""),
            entry.value.as_deref().unwrap_or("")
        );
        text.contains(['\r', '\n'])
    }) || markdown.split('\n').any(|line| {
        !js_trim(line).is_empty() && (!LINE.is_match(line) || line.matches('"').count() % 2 == 1)
    })
}

fn is_label(line: Option<&TreeLine>) -> bool {
    let Some(line) = line else {
        return false;
    };
    let Some(words) = line.words.as_deref() else {
        return false;
    };
    line.index.is_none()
        && line.role == "AXStaticText"
        && !words.is_empty()
        && utf16_len(words) <= 60
        && !words.ends_with(['.', '!', '?'])
}

/// The tree text with each lone label/value pair of display-only texts on one line
/// (- AXStaticText "Chip" = "Apple M5 Max"): two text lines that are their parent's only children.
pub fn pair_tree_text(markdown: &str) -> String {
    let raw: Vec<&str> = markdown.split('\n').collect();
    let parsed: Vec<Option<TreeLine>> = raw
        .iter()
        .map(|line| {
            let found = LINE.captures(line)?;
            let quoted = QUOTED.captures(found.get(4).map_or("", |m| m.as_str()));
            let words = quoted.as_ref().and_then(|q| q.get(2).or_else(|| q.get(1)));
            Some(TreeLine {
                depth: utf16_len(found.get(1).map_or("", |m| m.as_str())),
                role: found.get(3).map_or("", |m| m.as_str()).to_owned(),
                index: found.get(2).map(|m| number(m.as_str())),
                words: words.map(|w| js_trim(&unquote(w.as_str())).to_owned()),
            })
        })
        .collect();
    let at_ = |at: usize| parsed.get(at).and_then(Option::as_ref);
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let first = at_(at);
        let second = at_(at + 1);
        let before = at.checked_sub(1).and_then(at_);
        let after = at_(at + 2);
        if let (Some(first), Some(second)) = (first, second) {
            let lone = second.depth == first.depth
                && before.is_none_or(|b| b.depth < first.depth)
                && after.is_none_or(|a| a.depth < first.depth);
            if lone
                && is_label(Some(first))
                && second.index.is_none()
                && second.role == "AXStaticText"
                && second.words.as_deref().is_some_and(|w| !w.is_empty())
            {
                let quote = |s: &str| serde_json::Value::from(s).to_string();
                out.push(format!(
                    "{}- AXStaticText {} = {}",
                    " ".repeat(first.depth),
                    quote(first.words.as_deref().unwrap_or("")),
                    quote(second.words.as_deref().unwrap_or(""))
                ));
                at += 2;
                continue;
            }
        }
        out.push(raw[at].to_owned());
        at += 1;
    }
    out.join("\n")
}

#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static NAMED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[nN][aA][mM][eE]:([^\n]*)\n").expect("valid regex"));

/// A custom action the driver reports as name:<label>\ntarget:…\nselector:… shows as its label.
pub fn action_name(action: &str) -> String {
    let named = NAMED
        .captures(action)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str());
    js_trim(named.unwrap_or(action)).to_owned()
}

// /…/gi without u: ASCII case folding only, so the words are spelled as ASCII classes.
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static ACTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"[nN][aA][mM][eE]:([^,\]\\]*?)\\[nN][tT][aA][rR][gG][eE][tT]:[^,\]]*?\\[nN][sS][eE][lL][eE][cC][tT][oO][rR]:[^,\]]*",
    )
    .expect("valid regex")
});

/// The same, inside the tree text's actions=[…] lists, where the driver escapes the newlines.
pub fn clean_action_text(markdown: &str) -> String {
    ACTION.replace_all(markdown, "$1").into_owned()
}

/// Actions every container offers; an element with only these is not a control.
const PASSIVE_ACTIONS: &[&str] = &[
    "AXShowDefaultUI",
    "AXShowAlternateUI",
    "AXShowMenu",
    "AXScrollToVisible",
    "AXRaise",
];
const FIELD_ROLES: &[&str] = &[
    "AXTextField",
    "AXSearchField",
    "AXTextArea",
    "AXComboBox",
    "AXSecureTextField",
];
const CONTROL_ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXSlider",
    "AXLink",
    "AXTab",
    "AXDisclosureTriangle",
    "AXIncrementor",
    "AXColorWell",
];

/// What an interactive-only read keeps: controls with an action of their own, every text field,
/// disabled controls (shown with enabled:false, so a flow's next step stays visible), and named
/// rows and cells.
pub fn is_interactive(role: &str, name: &str, actions: Option<&[String]>) -> bool {
    FIELD_ROLES.contains(&role)
        || CONTROL_ROLES.contains(&role)
        || actions
            .unwrap_or(&[])
            .iter()
            .any(|action| !PASSIVE_ACTIONS.contains(&action.as_str()))
        || (NAMED_BY_TEXT.contains(&role) && !name.is_empty())
}

/// The tree text narrowed to the numbered lines in keep, the unnumbered text under them (which may
/// name them), and the lines above them, which stay as context without their numbers.
pub fn keep_tree_lines(markdown: &str, keep: &HashSet<usize>) -> String {
    let raw: Vec<&str> = markdown.split('\n').collect();
    let mut included = HashSet::new();
    let mut open: Vec<(usize, usize, Option<usize>)> = Vec::new();
    for (position, line) in raw.iter().enumerate() {
        let Some(parsed) = LINE.captures(line) else {
            continue;
        };
        let depth = utf16_len(parsed.get(1).map_or("", |m| m.as_str()));
        while open.last().is_some_and(|(d, _, _)| *d >= depth) {
            open.pop();
        }
        let index = parsed.get(2).map(|m| number(m.as_str()));
        let owner = open.iter().rev().find_map(|(_, _, index)| *index);
        let wanted = match index {
            None => owner.is_some_and(|o| keep.contains(&o)),
            Some(index) => keep.contains(&index),
        };
        if wanted {
            included.insert(position);
            included.extend(open.iter().map(|(_, p, _)| *p));
        }
        open.push((depth, position, index));
    }
    raw.iter()
        .enumerate()
        .filter(|(position, _)| included.contains(position))
        .map(|(_, line)| {
            let digits = LINE
                .captures(line)
                .and_then(|c| c.get(2))
                .map(|m| m.as_str());
            match digits {
                Some(digits) if !keep.contains(&number(digits)) => {
                    line.replacen(&format!("[{digits}] "), "", 1)
                }
                _ => (*line).to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::LINE);
        std::sync::LazyLock::force(&super::QUOTED);
        std::sync::LazyLock::force(&super::MARKER_AT);
        std::sync::LazyLock::force(&super::TITLE_MARKER);
        std::sync::LazyLock::force(&super::NAMED);
        std::sync::LazyLock::force(&super::ACTION);
    }
}
