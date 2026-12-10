//! Port of v1 apps/server/src/screenCode/DesktopObservationBudget.ts @ 916b5ccc1b2
//!
//! What an over-budget desktop observation gives up first. Window chrome (toolbar, tabs, search,
//! headers) outlasts the body of tables and lists, visible elements outlast those outside the
//! window, and a table row keeps its line, with its cells' words, after its cells' numbers go.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Clone)]
struct Line {
    depth: usize,
    index: Option<usize>,
    role: String,
}
/// The local equivalent of v1's `Placed` interface.
#[derive(Clone, Debug)]
pub struct Placed {
    pub index: usize,
    pub role: String,
    pub name: String,
    pub actions: Option<Vec<String>>,
    pub frame: Option<Viewport>,
}
/// The viewport in which elements are placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[allow(
    clippy::unwrap_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)- (?:\[([0-9]+)\] )?([A-Za-z0-9_]+)").unwrap());
const TABLES: &[&str] = &["AXTable", "AXOutline", "AXList", "AXBrowser", "AXGrid"];
const ROWS: &[&str] = &["AXRow", "AXOutlineRow"];
const HEADERS: &[&str] = &["AXColumn", "AXHeader"];
const CONTAINERS: &[&str] = &[
    "AXGroup",
    "AXScrollArea",
    "AXSplitGroup",
    "AXLayoutArea",
    "AXUnknown",
];
const PASSIVE: &[&str] = &[
    "AXShowDefaultUI",
    "AXShowAlternateUI",
    "AXShowMenu",
    "AXScrollToVisible",
    "AXRaise",
];
fn parse_lines(raw: &[&str]) -> Vec<Option<Line>> {
    raw.iter()
        .map(|text| {
            LINE.captures(text).map(|m| Line {
                depth: m[1].encode_utf16().count(),
                index: m.get(2).and_then(|n| n.as_str().parse().ok()),
                role: m[3].to_owned(),
            })
        })
        .collect()
}
/// Walks the tree, giving each line its nearest numbered ancestor and its ancestors' roles.
fn walk(lines: &[Option<Line>], mut visit: impl FnMut(&Line, Option<usize>, &[Line], usize)) {
    let mut open: Vec<Line> = Vec::new();
    for (position, line) in lines.iter().enumerate() {
        let Some(line) = line else { continue };
        while open.last().is_some_and(|p| p.depth >= line.depth) {
            open.pop();
        }
        let owner = open.iter().rev().find_map(|p| p.index);
        visit(line, owner, &open, position);
        open.push(line.clone());
    }
}
fn outside(
    element: &Placed,
    viewport: Option<Viewport>,
    frames: Option<&HashMap<usize, Viewport>>,
) -> bool {
    let frame = match frames {
        Some(frames) => frames.get(&element.index).copied(),
        None => element.frame,
    };
    match (viewport, frame) {
        (Some(v), Some(f)) => {
            f.x + f.width <= v.x
                || f.y + f.height <= v.y
                || f.x >= v.x + v.width
                || f.y >= v.y + v.height
        }
        _ => false,
    }
}
/// The elements given up by an over-budget read.
#[derive(Debug, PartialEq, Eq)]
pub struct DesktopCut {
    /// Element indexes in the order they are given up.
    pub order: Vec<usize>,
    /// Rows whose cells go before they do: their line carries the cells' words.
    /// In insertion order, as v1's Set.
    pub compact_rows: Vec<usize>,
}
/// The order an over-budget read drops elements in: unnamed action-less containers that hold
/// other elements, rows a same-named actionable cell covers, the cells of table rows (whose rows
/// then carry their words), table body outside the window and then the rest of it, chrome
/// outside the window, and last whatever remains from the end.
/// `frames` supplies each element's frame by index in the viewport's space when needed.
pub fn desktop_cut_order(
    elements: &[Placed],
    markdown: &str,
    viewport: Option<Viewport>,
    frames: Option<&HashMap<usize, Viewport>>,
) -> DesktopCut {
    let mut body = HashSet::new();
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    let by_index: HashMap<_, _> = elements.iter().map(|e| (e.index, e)).collect();
    walk(
        &parse_lines(&markdown.split('\n').collect::<Vec<_>>()),
        |line, owner, ancestors, _| {
            let Some(index) = line.index else { return };
            let table = ancestors
                .iter()
                .position(|a| TABLES.contains(&a.role.as_str()));
            let inside = table.map_or(&[][..], |t| &ancestors[t + 1..]);
            // Column headers and sort buttons sit inside the table but are chrome.
            let header = HEADERS.contains(&line.role.as_str())
                || inside.iter().any(|a| HEADERS.contains(&a.role.as_str()))
                || (line.role == "AXButton"
                    && !inside.iter().any(|a| ROWS.contains(&a.role.as_str())));
            if table.is_some() && !header {
                body.insert(index);
            }
            // Only listed elements count as children, so a list holds no index the read left out.
            if let Some(owner) = owner.filter(|_| by_index.contains_key(&index)) {
                children.entry(owner).or_default().push(index);
            }
        },
    );
    let acts = |e: &Placed| {
        e.actions
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|a| !PASSIVE.contains(&a.as_str()))
    };
    let mut order = Vec::new();
    let mut taken = HashSet::new();
    fn take(
        index: usize,
        by_index: &HashMap<usize, &Placed>,
        taken: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) {
        if by_index.contains_key(&index) && taken.insert(index) {
            order.push(index);
        }
    }
    for e in elements {
        if CONTAINERS.contains(&e.role.as_str())
            && e.name.is_empty()
            && !acts(e)
            && children.get(&e.index).is_some_and(|c| !c.is_empty())
        {
            take(e.index, &by_index, &mut taken, &mut order);
        }
    }
    for e in elements {
        if !ROWS.contains(&e.role.as_str()) {
            continue;
        }
        if let Some([kid]) = children.get(&e.index).map(Vec::as_slice)
            && let Some(cell) = by_index.get(kid)
            && !cell.name.is_empty()
            && cell.name == e.name
            && acts(cell)
        {
            take(e.index, &by_index, &mut taken, &mut order);
        }
    }
    let mut compact_rows = Vec::new();
    for e in elements {
        if ROWS.contains(&e.role.as_str())
            && body.contains(&e.index)
            && !taken.contains(&e.index)
            && let Some(cells) = children.get(&e.index).filter(|c| !c.is_empty())
        {
            if !compact_rows.contains(&e.index) {
                compact_rows.push(e.index);
            }
            for cell in cells {
                take(*cell, &by_index, &mut taken, &mut order);
            }
        }
    }
    // From the end: table body outside the window, the rest of it, chrome outside it, then all.
    for phase in 0..4 {
        for e in elements.iter().rev() {
            if match phase {
                0 => body.contains(&e.index) && outside(e, viewport, frames),
                1 => body.contains(&e.index),
                2 => outside(e, viewport, frames),
                _ => true,
            } {
                take(e.index, &by_index, &mut taken, &mut order);
            }
        }
    }
    DesktopCut {
        order,
        compact_rows,
    }
}
/// The tree text after a cut: a dropped element's line and the plain lines under it go, while a
/// kept element keeps its line even when its parent went; a compacted row's line ends with its
/// dropped cells' words (`| WindowServer | 72.9`).
pub fn cut_tree_text(
    markdown: &str,
    dropped: &HashSet<usize>,
    compact_rows: &HashSet<usize>,
    words_of: impl Fn(usize) -> String,
) -> String {
    let raw: Vec<_> = markdown.split('\n').collect();
    let lines = parse_lines(&raw);
    let mut keep = vec![true; raw.len()];
    let mut row_words: HashMap<usize, Vec<String>> = HashMap::new();
    walk(&lines, |line, owner, _, position| {
        let Some(index) = line.index else {
            keep[position] = owner.is_none_or(|o| !dropped.contains(&o));
            return;
        };
        if !dropped.contains(&index) {
            return;
        }
        keep[position] = false;
        if let Some(owner) = owner.filter(|o| compact_rows.contains(o) && !dropped.contains(o)) {
            let words = words_of(index).trim().to_owned();
            if !words.is_empty() {
                row_words.entry(owner).or_default().push(words);
            }
        }
    });
    raw.iter()
        .enumerate()
        .filter(|(i, _)| keep[*i])
        .map(|(i, text)| {
            match lines[i]
                .as_ref()
                .and_then(|l| l.index)
                .and_then(|n| row_words.get(&n))
            {
                Some(words) => {
                    let suffix = format!(" | {}", words.join(" | "));
                    let suffix: String = suffix
                        .chars()
                        .scan(0, |n, c| {
                            *n += c.len_utf16();
                            (*n <= 200).then_some(c)
                        })
                        .collect();
                    format!("{text}{suffix}")
                }
                None => (*text).to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// What an over-budget desktop read left out, and where the next part starts (≤ 200 characters).
pub fn cut_detail(dropped: &[usize], next: Option<usize>) -> String {
    let mut sorted = dropped.to_vec();
    sorted.sort_unstable();
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < sorted.len() {
        let mut end = start;
        while end + 1 < sorted.len() && sorted[end].checked_add(1) == Some(sorted[end + 1]) {
            end += 1;
        }
        ranges.push(if start == end {
            format!("[{}]", sorted[start])
        } else {
            format!("[{}]–[{}]", sorted[start], sorted[end])
        });
        start = end + 1;
    }
    let tail = next.map_or_else(
        || ".".to_owned(),
        |n| format!("; observe({{after:{n}}}) reads the next part."),
    );
    let head = format!("Left out {} elements (", sorted.len());
    let mut list = ranges.join(", ");
    let room = 200usize.saturating_sub(head.len() + tail.len() + 1);
    if list.encode_utf16().count() > room {
        list = format!(
            "{}…",
            list.chars()
                .take(room.saturating_sub(1))
                .collect::<String>()
        );
    }
    format!("{head}{list}){tail}")
}
#[cfg(test)]
mod tests {
    use super::*;
    fn e(index: usize, role: &str, name: &str) -> Placed {
        Placed {
            index,
            role: role.into(),
            name: name.into(),
            actions: None,
            frame: None,
        }
    }
    #[test]
    fn order_compacts_rows_and_preserves_chrome() {
        let elements = vec![
            e(0, "AXTable", ""),
            e(1, "AXRow", "row"),
            e(2, "AXCell", "value"),
            e(3, "AXButton", "sort"),
        ];
        let cut = desktop_cut_order(
            &elements,
            "- [0] AXTable\n  - [1] AXRow\n    - [2] AXCell\n  - [3] AXButton",
            None,
            None,
        );
        assert_eq!(cut.order, vec![2, 1, 3, 0]);
        assert_eq!(cut.compact_rows, vec![1]);
    }
    #[test]
    fn order_handles_actionable_rows_and_frame_overrides() {
        let mut cell = e(2, "AXCell", "same");
        cell.actions = Some(vec!["AXPress".into()]);
        let elements = vec![
            e(0, "AXTable", ""),
            e(1, "AXRow", "same"),
            cell,
            e(3, "AXButton", "chrome"),
        ];
        let viewport = Viewport {
            x: 0.,
            y: 0.,
            width: 10.,
            height: 10.,
        };
        let frames = HashMap::from([(
            3,
            Viewport {
                x: 10.,
                y: 0.,
                width: 1.,
                height: 1.,
            },
        )]);
        let cut = desktop_cut_order(
            &elements,
            "- [0] AXTable\n  - [1] AXRow\n    - [2] AXCell\n  - [3] AXButton",
            Some(viewport),
            Some(&frames),
        );
        assert_eq!(cut.order, vec![1, 2, 3, 0]);
        assert!(cut.compact_rows.is_empty());
    }
    #[test]
    fn cut_keeps_child_and_compacts_words() {
        let text = "- [0] AXRow\n  - [1] AXCell\n    - AXStaticText value\n  - [2] AXButton";
        assert_eq!(
            cut_tree_text(text, &HashSet::from([1]), &HashSet::from([0]), |_| {
                " value ".into()
            }),
            "- [0] AXRow | value\n  - [2] AXButton"
        );
        assert_eq!(
            cut_tree_text(text, &HashSet::from([0]), &HashSet::new(), |_| String::new(
            )),
            "  - [1] AXCell\n    - AXStaticText value\n  - [2] AXButton"
        );
    }
    #[test]
    fn detail_ranges_and_pagination() {
        assert_eq!(
            cut_detail(&[4, 2, 3, 8], Some(9)),
            "Left out 4 elements ([2]–[4], [8]); observe({after:9}) reads the next part."
        );
        assert_eq!(cut_detail(&[], None), "Left out 0 elements ().");
        assert!(
            cut_detail(&(0..500).map(|n| n * 2).collect::<Vec<_>>(), None)
                .encode_utf16()
                .count()
                <= 200
        );
    }
}

#[cfg(test)]
mod literal_pattern_tests {
    #[test]
    fn literal_patterns_compile() {
        std::sync::LazyLock::force(&super::LINE);
    }
}
