//! State marks on an app read's numbered lines: `[on]` / `[off]` on switches, checkboxes and toggle buttons, and
//! `[selected]` on selected rows, tabs and radio buttons. The driver reports these as element fields, but its
//! tree text leaves out toggles and tabs, so an agent could not tell a switch that is on from one that is
//! off without another read. The mark ends the element's line; nothing else in the text changes, and a
//! control whose state is mixed or unclear gets no mark.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::observations::{DraftElement, Toggled};
use super::tree_text::{JS_S, number};

pub const ON_MARK: &str = " [on]";
pub const OFF_MARK: &str = " [off]";
pub const SELECTED_MARK: &str = " [selected]";
/// What a diff adds to a changed line whose words are the same. It follows the line's mark.
pub const SAME_WORDS_NOTE: &str = " (changed in a part this line leaves out)";

// A numbered line of a full read ("  - [12] AXRow …") or of a diff ("~ [12] …", "+ [12] …").
#[allow(
    clippy::expect_used,
    reason = "literal pattern; literal_pattern_tests forces it to compile"
)]
static NUMBERED_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:[{JS_S}]*- |[~+] )\[([0-9]+)\] ")).expect("valid regex")
});

/// A role without its platform's spelling: AXCheckBox, "check box" and check_box are all checkbox.
fn plain_role(role: &str) -> String {
    let bare: String = role
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    bare.strip_prefix("ax").map(str::to_owned).unwrap_or(bare)
}

/// Rows a selection covers: macOS AXRow / AXOutlineRow / AXCell, UIA ListItem / TreeItem /
/// DataItem, AT-SPI list item / table row / table cell / tree item.
fn is_row(plain: &str) -> bool {
    matches!(
        plain,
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

/// One of a group, of which one is selected. A macOS tab is an AXRadioButton.
fn is_choice(plain: &str) -> bool {
    matches!(plain, "tab" | "tabitem" | "pagetab" | "radiobutton")
}

/// The state of a switch, checkbox or toggle button from the driver's fields; None for any other element.
/// macOS reports a switch as an AXButton with the subrole AXSwitch.
pub fn toggled(entry: &Map<String, Value>) -> Option<Toggled> {
    let is_toggle = ["role", "subrole", "role_canonical"]
        .iter()
        .filter_map(|key| entry.get(*key)?.as_str())
        .any(|role| {
            matches!(
                plain_role(role).as_str(),
                "checkbox" | "switch" | "toggle" | "togglebutton"
            )
        });
    if !is_toggle {
        return None;
    }
    let states: Vec<&str> = entry
        .get("states")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let has = |names: &[&str]| states.iter().any(|s| names.contains(s));
    if has(&["indeterminate", "mixed"]) {
        return Some(Toggled::Unclear);
    }
    let listed = has(&["checked", "pressed", "on"]).then_some(Toggled::On);
    let value = match entry.get("value") {
        Some(Value::String(text)) => text.trim().to_ascii_lowercase(),
        Some(value @ (Value::Number(_) | Value::Bool(_))) => value.to_string(),
        _ => String::new(),
    };
    let valued = match value.as_str() {
        "1" | "true" | "on" => Some(Toggled::On),
        "0" | "false" | "off" => Some(Toggled::Off),
        "" => None,
        _ => Some(Toggled::Unclear),
    };
    Some(match (listed, valued) {
        (Some(listed), Some(valued)) if listed != valued => Toggled::Unclear,
        (Some(state), _) | (None, Some(state)) => state,
        (None, None) => Toggled::Unclear,
    })
}

/// Whether a change of this element's state can pass without a word in the driver's text, so that the
/// driver's own diff says nothing changed. A selected row is not one: the pinned driver's text marks it, and
/// its diff lists the rows a new selection touches.
pub fn driver_text_leaves_out_state(element: &DraftElement) -> bool {
    element.toggled.is_some() || is_choice(&plain_role(&element.role))
}

fn mark_of(element: &DraftElement) -> Option<&'static str> {
    match element.toggled {
        Some(Toggled::On) => Some(ON_MARK),
        Some(Toggled::Off) => Some(OFF_MARK),
        Some(Toggled::Unclear) => None,
        None => {
            let plain = plain_role(&element.role);
            (element.selected == Some(true) && (is_row(&plain) || is_choice(&plain)))
                .then_some(SELECTED_MARK)
        }
    }
}

/// The indexed text with each element's mark at the end of its numbered line. Text without such an
/// element comes back borrowed, unchanged.
pub fn mark_states<'a>(text: &'a str, elements: &[DraftElement]) -> Cow<'a, str> {
    let marks: HashMap<usize, &'static str> = elements
        .iter()
        .filter_map(|e| Some((e.index?, mark_of(e)?)))
        .collect();
    if marks.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut changed = false;
    let lines: Vec<Cow<'_, str>> = text
        .split('\n')
        .map(|line| {
            let mark = NUMBERED_LINE
                .captures(line)
                .and_then(|c| c.get(1))
                .and_then(|m| marks.get(&number(m.as_str())));
            match mark {
                Some(mark)
                    if !line
                        .strip_suffix(SAME_WORDS_NOTE)
                        .unwrap_or(line)
                        .ends_with(mark) =>
                {
                    changed = true;
                    Cow::Owned(format!("{line}{mark}"))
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
    use serde_json::json;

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
        let marked = mark_states(text, &elements);
        assert_eq!(
            marked,
            "- [0] AXWindow \"Docs\"\n  - [1] AXOutline\n    - [2] AXRow \"a.txt\" [selected]\n      - [3] AXCell\n        - [4] AXTextField \"a.txt\"\n    - [5] AXRow \"b.txt\" [id=row-b actions=[AXShowMenu]] [selected]\n    - [6] AXRow \"c.txt\""
        );
        // Idempotent: a second pass adds nothing.
        assert_eq!(mark_states(&marked, &elements), marked);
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
            mark_states(text, &elements),
            "~ [7] ListItem \"Report\" [selected]\n+ [8] table row \"x\" [selected]\n- [9] TreeItem \"y\""
        );
    }

    #[test]
    fn text_without_a_selected_row_stays_borrowed() {
        let text = "- [2] AXRow \"a.txt\"";
        assert!(matches!(
            mark_states(text, &[row(2, "AXRow", Some(false))]),
            Cow::Borrowed(_)
        ));
        // A selected row whose line the text does not number (an unverified line) is not marked.
        assert!(matches!(
            mark_states("- AXRow \"a.txt\"", &[row(2, "AXRow", Some(true))]),
            Cow::Borrowed(_)
        ));
    }

    fn entry(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn a_toggles_state_comes_from_the_drivers_fields() {
        use Toggled::{Off, On, Unclear};
        for (fields, expected) in [
            // As the pinned macOS driver reports a checkbox, a switch, a toggle button and a mixed checkbox.
            (
                json!({"role": "AXCheckBox", "role_canonical": "checkbox", "states": ["focused", "checked", "selected"], "value": "1"}),
                Some(On),
            ),
            (
                json!({"role": "AXCheckBox", "states": [], "value": "0"}),
                Some(Off),
            ),
            (
                json!({"role": "AXButton", "subrole": "AXSwitch", "role_canonical": "button", "states": [], "value": "0"}),
                Some(Off),
            ),
            (
                json!({"role": "AXCheckBox", "subrole": "AXToggle", "states": ["checked"], "value": "1"}),
                Some(On),
            ),
            (
                json!({"role": "AXCheckBox", "states": ["indeterminate"], "value": "2"}),
                Some(Unclear),
            ),
            // Other platforms' names.
            (
                json!({"role": "check box", "states": ["checked"]}),
                Some(On),
            ),
            (json!({"role": "toggle button", "value": false}), Some(Off)),
            // Nothing is guessed.
            (json!({"role": "CheckBox"}), Some(Unclear)),
            (
                json!({"role": "AXCheckBox", "states": ["checked"], "value": "0"}),
                Some(Unclear),
            ),
            (
                json!({"role": "AXCheckBox", "label": "Wi-Fi [on]"}),
                Some(Unclear),
            ),
            (json!({"role": "AXButton", "value": "1"}), None),
            (
                json!({"role": "AXRadioButton", "states": ["checked"], "value": "1"}),
                None,
            ),
        ] {
            assert_eq!(toggled(&entry(fields.clone())), expected, "{fields}");
        }
    }

    #[test]
    fn toggles_and_tabs_are_marked_on_their_own_lines() {
        let text = "- [0] AXWindow \"Settings\"\n  - [1] AXCheckBox \"Wi-Fi\" [actions=[press]]\n  - [2] AXButton (Bluetooth)\n  - [3] AXCheckBox \"Some\"\n  - [4] AXRadioButton \"General\"\n  - [5] AXRadioButton \"Advanced\"";
        let toggle = |index, state| DraftElement {
            toggled: Some(state),
            // The driver also calls a checked checkbox selected.
            selected: Some(true),
            ..row(index, "AXCheckBox", None)
        };
        let elements = [
            toggle(1, Toggled::On),
            toggle(2, Toggled::Off),
            toggle(3, Toggled::Unclear),
            row(4, "AXRadioButton", Some(true)),
            row(5, "AXRadioButton", Some(false)),
        ];
        let marked = mark_states(text, &elements);
        assert_eq!(
            marked,
            "- [0] AXWindow \"Settings\"\n  - [1] AXCheckBox \"Wi-Fi\" [actions=[press]] [on]\n  - [2] AXButton (Bluetooth) [off]\n  - [3] AXCheckBox \"Some\"\n  - [4] AXRadioButton \"General\" [selected]\n  - [5] AXRadioButton \"Advanced\""
        );
        assert_eq!(mark_states(&marked, &elements), marked);
        // A diff puts its note after the mark; the line is not marked again.
        let noted = format!("~ [1] AXCheckBox \"Wi-Fi\"{ON_MARK}{SAME_WORDS_NOTE}");
        assert_eq!(mark_states(&noted, &elements), noted);
    }
}
