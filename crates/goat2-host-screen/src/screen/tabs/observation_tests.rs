//! What the rows of an observation say, whole and as a diff.

use super::super::StoredTabObservation;
use super::{BuiltObservation, ObserveMeta, build_observation, render_element_body};
use serde_json::{Value, json};

fn list(values: &Value) -> &[Value] {
    values.as_array().unwrap()
}

/// Elements with ids from 1 on, and the row each reads as.
fn row_cases() -> Vec<(Value, String)> {
    let cases = json!([
        [{"role": "checkbox", "name": "Terms", "states": ["checked"], "field": {"kind": "checkbox", "filled": true}},
            "checkbox [checked] \"Terms\""],
        [{"role": "radio", "name": "Red", "field": {"kind": "radio", "filled": true}}, "radio \"Red\""],
        [{"role": "combobox", "name": "Size", "field": {"kind": "select", "filled": true, "selected": ["Large"]}},
            "combobox \"Size\" selected=\"Large\""],
        [{"role": "combobox", "field": {"options": [{"index": 1, "label": "a\"b"}, {"index": 3, "label": "c", "disabled": true}], "moreOptions": 4}},
            "combobox options=[1 \"a\\\"b\", 3 \"c\" (disabled), +4 more]"],
        [{"role": "slider", "name": "Volume", "field": {"kind": "range", "filled": true, "value": "4"}},
            "slider \"Volume\" value=\"4\""],
        [{"role": "button", "name": "Upload", "field": {"kind": "file", "filled": true}},
            "button (type=file) [filled] \"Upload\""],
        [{"role": "textbox", "omitted": "sensitive", "field": {"kind": "password", "filled": true}},
            "textbox (omitted: sensitive)"],
        [{"role": "textbox", "name": "줄\n\"q\" \\ 'x'\u{301}", "states": ["busy", "offscreen", "", "busy", 7, "focused", "required", "modal", "checked"],
            "field": {"kind": "file", "required": true, "filled": true}},
            "textbox (type=file) [checked, filled, required, focused, offscreen, busy, modal] \"줄\\n\\\"q\\\" \\\\ 'x'\\u{301}\""],
        [{"field": {"selected": ["A \"1\"", "", "\u{301}B'\n", 3, "C"], "required": false, "value": "줄\r\n"}, "name": ""},
            "generic \"\" selected=\"A \\\"1\\\", , \\u{301}B'\\n, C\" value=\"줄\\r\\n\""],
        [{"role": "textbox", "states": ["checked", "disabled"], "field": {"kind": "email", "placeholder": "a@b.c \"x\"", "value": "", "selected": [1]}},
            "textbox [checked, disabled] placeholder=\"a@b.c \\\"x\\\"\""],
        [{"text": "본문 \"raw\"", "href": "https://example.com/?q=\"1\""}, "generic 본문 \"raw\" -> https://example.com/?q=\"1\""],
        [{"role": "canvas", "name": "Chart", "bounds": {"width": 300.5, "height": 149.4}, "states": ["pointer"]}, "canvas [size=301x149] [pointer] \"Chart\""],
        [{"role": "canvas", "bounds": {"width": -5.0, "height": 10}}, "canvas"],
        [{"role": "canvas", "bounds": {"width": 5}}, "canvas"],
        [{"role": "canvas", "bounds": {"width": 0, "height": 10}, "field": {"selected": ["", "a"]}}, "canvas selected=\", a\""],
        [{}, "generic"],
    ]);
    let numbered = (1..).zip(list(&cases)).map(|(id, case)| {
        let mut element = case[0].clone();
        element["backendNodeId"] = json!(id);
        (element, case[1].as_str().unwrap().to_owned())
    });
    numbered.collect()
}

#[test]
fn every_row_says_what_its_element_is_in_one_order() {
    let mut shared = String::from("kept");
    for (element, row) in row_cases() {
        let start = shared.len();
        render_element_body(&mut shared, &element);
        assert_eq!(&shared[start..], row, "{element}");
    }
    assert!(shared.starts_with("kept"), "rows are only appended");
}

fn page_text(page: &Value, previous: Option<&StoredTabObservation>) -> BuiltObservation {
    let meta = ObserveMeta {
        interactive_only: false,
        full_page: true,
        scope: None,
        want_diff: previous.is_some(),
        base_observation_id: None,
        delta_capable: false,
    };
    build_observation(page, &json!({"id": "tab-1"}), 1, false, &meta, previous)
}

fn page(elements: Value) -> Value {
    json!({"url": "https://example.com", "surfaceGeneration": 1, "elements": elements})
}

fn text_of(built: &BuiltObservation) -> &str {
    built.shown["indexedText"].as_str().unwrap()
}

#[track_caller]
fn assert_starts(built: &BuiltObservation, start: &str) {
    let text = text_of(built);
    assert!(text.starts_with(start), "no {start:?} at the start: {text}");
}

#[test]
fn full_and_diff_snapshots_keep_their_text_with_one_shared_buffer() {
    let (elements, rows): (Vec<Value>, Vec<String>) = row_cases().into_iter().unzip();
    let numbered = (1..).zip(rows).map(|(id, row)| format!("[{id}] {row}"));
    let numbered: Vec<String> = numbered.collect();
    let first = page_text(&page(json!(elements)), None);
    assert_eq!(text_of(&first), numbered.join("\n"));
    let rows = first.rows.iter().map(|range| &first.text[range.clone()]);
    let rows: Vec<&str> = rows.collect();
    assert_eq!(rows, numbered);

    // One row changed, the second removed, one added: the diff lines and the whole text of the new snapshot.
    let mut next = elements.clone();
    next[0]["name"] = json!("Renamed \"now\"");
    next.remove(1);
    next.push(json!({"role": "button", "name": "New", "backendNodeId": 90_000}));
    let next = page(json!(next));
    let second = page_text(&next, Some(&first.snapshot));
    assert_eq!(second.shown["mode"], "diff", "{}", second.shown);
    let renamed = numbered[0].replace("\"Terms\"", "\"Renamed \\\"now\\\"\"");
    let new = format!("[{}] button \"New\"", elements.len() + 1);
    let diff = format!("~ {renamed}\n+ {new}\n- {}", numbered[1]);
    assert_eq!(text_of(&second), diff);
    let mut whole = numbered;
    whole[0] = renamed;
    whole.remove(1);
    whole.push(new);
    assert_eq!(second.text.as_str(), whole.join("\n"));

    let third = page_text(&next, Some(&second.snapshot));
    assert_starts(&third, "no change since ");
}

/// A change the row's text cannot show still names the row, so "no change" is only said when nothing changed.
#[test]
fn a_diff_names_every_row_that_changed() {
    let field = |filled: bool| json!([{"backendNodeId": 1, "role": "textbox", "name": "Email", "field": {"kind": "email", "filled": filled}}]);
    let heading = |level: u64| json!([{"backendNodeId": 1, "role": "heading", "name": "Plan", "level": level}]);
    let task =
        |id: u64| json!({"backendNodeId": id, "role": "listitem", "name": format!("Task {id}")});
    let tasks = |ids: [u64; 3]| json!(ids.map(task));
    let same = "no change since ";
    for (from, to, diff) in [
        (
            field(false),
            field(true),
            "~ [1] textbox [filled] \"Email\"",
        ),
        (field(true), field(false), "~ [1] textbox \"Email\""),
        (heading(2), heading(3), "~ [1] heading \"Plan\""),
        (tasks([1, 2, 3]), tasks([3, 1, 2]), "(order changed)"),
        (tasks([3, 1, 2]), tasks([3, 1, 2]), same),
    ] {
        let first = page_text(&page(from), None);
        let second = page_text(&page(to), Some(&first.snapshot));
        assert_starts(&second, diff);
        assert!(diff == same || text_of(&second) == diff, "{diff}");
    }
}

#[test]
fn a_child_that_only_repeats_its_parents_name_gets_no_row_and_keeps_the_numbers() {
    let elements = json!([
        {"frameId": "f", "backendNodeId": 1, "role": "button", "name": "Save  all"},
        {"frameId": "f", "backendNodeId": 2, "parentBackendNodeId": 1, "role": "generic", "name": "Save all", "states": ["offscreen"]},
        {"frameId": "f", "backendNodeId": 3, "parentBackendNodeId": 2, "role": "text", "text": " Save all "},
        // Each of these says or does something its parent's row does not.
        {"frameId": "f", "backendNodeId": 4, "parentBackendNodeId": 1, "role": "text", "text": "Save all files"},
        {"frameId": "f", "backendNodeId": 5, "parentBackendNodeId": 1, "role": "link", "name": "Save all"},
        {"frameId": "f", "backendNodeId": 6, "parentBackendNodeId": 1, "role": "generic", "name": "Save all", "states": ["pointer"]},
        {"frameId": "f", "backendNodeId": 7, "parentBackendNodeId": 1, "role": "generic", "name": "Save all", "href": "https://example.com/"},
        {"frameId": "g", "backendNodeId": 8, "parentBackendNodeId": 1, "role": "text", "text": "Save all"},
        {"frameId": "f", "backendNodeId": 9, "parentBackendNodeId": 77, "role": "text", "text": "Save all"},
        {"frameId": "f", "backendNodeId": 10, "parentBackendNodeId": 1, "role": "text", "omitted": "sensitive", "text": "Save all"},
        {"frameId": "f", "backendNodeId": 11, "parentBackendNodeId": 1, "role": "generic"},
    ]);
    let built = page_text(&page(elements.clone()), None);
    let shown = list(&built.shown["elements"]).iter();
    let numbers: Vec<u64> = shown.map(|e| e["index"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [1, 4, 5, 6, 7, 8, 9, 10, 11]);
    let rows: Vec<&str> = text_of(&built).lines().collect();
    let first = ["[1] button \"Save  all\"", "[4] text Save all files"];
    assert!(rows.len() == built.rows.len() && rows[..2] == first);

    // A new element is numbered after every element of the base, left out or not.
    let mut next = elements;
    let new = json!({"frameId": "f", "backendNodeId": 12, "role": "button", "name": "New"});
    next.as_array_mut().unwrap().push(new);
    let second = page_text(&page(next), Some(&built.snapshot));
    assert_eq!(text_of(&second), "+ [12] button \"New\"");
}

#[test]
fn a_scrolled_page_says_where_it_is_in_one_line() {
    let at = |scroll: Value, previous: Option<&StoredTabObservation>| {
        let mut page = page(json!([{"backendNodeId": 1, "role": "button", "name": "Save"}]));
        page[if previous.is_none() {
            "scrolled"
        } else {
            "scroll"
        }] = scroll;
        page_text(&page, previous)
    };
    let first = at(json!({"x": 0, "y": 1200.4, "maxY": 5400}), None);
    assert_eq!(text_of(&first), "scroll: y=1200/5400\n[1] button \"Save\"");
    let still = at(json!({"y": 1200, "maxY": 5400}), Some(&first.snapshot));
    assert_starts(&still, "no change since ");
    let moved = json!({"x": 40, "y": 2000, "maxX": 80, "maxY": 5400});
    let moved = at(moved, Some(&still.snapshot));
    assert_starts(&moved, "scroll: y=2000/5400 x=40/80\nno change since ");
    // The last ones do not scroll, or their backend only says that boxes count from the viewport.
    let cases = json!([
        [{"x": 0, "y": 700}, "scroll: y=700"],
        [{"x": 0, "y": 0, "maxY": 900}, "scroll: y=0/900"],
        [{"x": 0, "y": 0, "maxX": 0, "maxY": 0}, null],
        [{"x": 0, "y": 0}, null],
        [{"x": null, "y": "9"}, null],
        [null, null],
    ]);
    for case in list(&cases) {
        let built = at(case[0].clone(), None);
        let mut lines = text_of(&built).lines();
        let scroll = lines.find(|line| line.starts_with("scroll:"));
        assert_eq!(scroll, case[1].as_str(), "{case}");
    }
}
