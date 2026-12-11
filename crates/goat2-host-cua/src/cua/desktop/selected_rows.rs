//! The `[selected]` mark on selected list, table and outline rows in an app read's indexed text
//! (live field retro 20261211.1, slice M1). The driver reports a row's selection as the element's
//! `selected` flag (or a `selected` state token), but the tree text the cell reads did not show
//! it, so an agent could not tell which Finder rows a keyboard selection covered without a
//! screenshot. The mark goes on the row's numbered line only; nothing else in the text changes.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::observations::DraftElement;
use super::tree_text::{JS_S, number};

/// The mark appended to a selected row's line.
pub const SELECTED_MARK: &str = " [selected]";

// A numbered line of a full read ("  - [12] AXRow …") or of a diff ("~ [12] …", "+ [12] …").
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static NUMBERED_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:[{JS_S}]*- |[~+] )\[([0-9]+)\] ")).expect("valid regex")
});

/// Rows a selection covers: macOS AXRow / AXOutlineRow / AXCell, UIA ListItem / TreeItem /
/// DataItem, AT-SPI list item / table row / table cell / tree item.
pub fn is_selectable_row_role(role: &str) -> bool {
    let bare: String = role
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    let bare = bare.strip_prefix("ax").unwrap_or(&bare);
    matches!(
        bare,
        "row"
            | "outlinerow"
            | "cell"
            | "listitem"
            | "treeitem"
            | "dataitem"
            | "tablerow"
            | "tablecell"
    )
}

/// The indexed text with `[selected]` after each numbered line whose element is a row the driver
/// reported selected. Text without such a row comes back borrowed, unchanged.
pub fn mark_selected_rows<'a>(text: &'a str, elements: &[DraftElement]) -> Cow<'a, str> {
    let selected: HashSet<usize> = elements
        .iter()
        .filter(|e| e.selected == Some(true) && is_selectable_row_role(&e.role))
        .filter_map(|e| e.index)
        .collect();
    if selected.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut changed = false;
    let lines: Vec<Cow<'_, str>> = text
        .split('\n')
        .map(|line| {
            let index = NUMBERED_LINE
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| number(m.as_str()));
            match index {
                Some(index) if selected.contains(&index) && !line.ends_with(SELECTED_MARK) => {
                    changed = true;
                    Cow::Owned(format!("{line}{SELECTED_MARK}"))
                }
                _ => Cow::Borrowed(line),
            }
        })
        .collect();
    if changed {
        Cow::Owned(lines.join("\n"))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(index: usize, role: &str, selected: Option<bool>) -> DraftElement {
        DraftElement {
            role: role.into(),
            name: format!("item {index}"),
            driver_token: format!("t{index}"),
            index: Some(index),
            selected,
            ..DraftElement::default()
        }
    }

    #[test]
    fn literal_patterns_compile() {
        LazyLock::force(&NUMBERED_LINE);
    }

    #[test]
    fn marks_only_selected_rows_on_their_numbered_lines() {
        let text = "- [0] AXWindow \"Docs\"\n  - [1] AXOutline\n    - [2] AXRow \"a.txt\"\n      - [3] AXCell\n        - [4] AXTextField \"a.txt\"\n    - [5] AXRow \"b.txt\" [id=row-b actions=[AXShowMenu]]\n    - [6] AXRow \"c.txt\"";
        let elements = [
            row(1, "AXOutline", Some(true)),
            row(2, "AXRow", Some(true)),
            row(4, "AXTextField", Some(true)),
            row(5, "AXRow", Some(true)),
            row(6, "AXRow", Some(false)),
        ];
        let marked = mark_selected_rows(text, &elements);
        assert_eq!(
            marked,
            "- [0] AXWindow \"Docs\"\n  - [1] AXOutline\n    - [2] AXRow \"a.txt\" [selected]\n      - [3] AXCell\n        - [4] AXTextField \"a.txt\"\n    - [5] AXRow \"b.txt\" [id=row-b actions=[AXShowMenu]] [selected]\n    - [6] AXRow \"c.txt\""
        );
        // Idempotent: a second pass adds nothing.
        assert_eq!(mark_selected_rows(&marked, &elements), marked);
    }

    #[test]
    fn diff_lines_and_other_platforms_rows_are_marked() {
        let text = "~ [7] ListItem \"Report\"\n+ [8] table row \"x\"\n- [9] TreeItem \"y\"";
        let elements = [
            row(7, "ListItem", Some(true)),
            row(8, "table row", Some(true)),
            row(9, "TreeItem", None),
        ];
        assert_eq!(
            mark_selected_rows(text, &elements),
            "~ [7] ListItem \"Report\" [selected]\n+ [8] table row \"x\" [selected]\n- [9] TreeItem \"y\""
        );
    }

    #[test]
    fn text_without_a_selected_row_stays_borrowed() {
        let text = "- [2] AXRow \"a.txt\"";
        assert!(matches!(
            mark_selected_rows(text, &[row(2, "AXRow", Some(false))]),
            Cow::Borrowed(_)
        ));
        // A selected row whose line the text does not number (an unverified line) is not marked.
        assert!(matches!(
            mark_selected_rows("- AXRow \"a.txt\"", &[row(2, "AXRow", Some(true))]),
            Cow::Borrowed(_)
        ));
    }
}
