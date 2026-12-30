//! The shared-buffer row renderer against the renderer it replaced, byte for byte.

use super::super::StoredTabObservation;
use super::{BuiltObservation, ObserveMeta, build_observation, render_element_body};
use serde_json::{Value, json};

/// Order of the compact state prefix: value states, then states that block or limit actuation, then visibility.
fn state_prefix_rank(state: &str) -> usize {
    const ORDER: &str = "checked mixed selected pressed expanded collapsed filled \
        disabled readonly required focused occluded offscreen";
    let mut known = ORDER.split(' ');
    known.position(|s| s == state).unwrap_or(usize::MAX)
}

fn reference_body(element: &Value) -> String {
    let role = element["role"].as_str().unwrap_or("generic");
    if let Some(reason) = element["omitted"].as_str() {
        return format!("{role} (omitted: {reason})");
    }
    let field = &element["field"];
    let mut body = role.to_owned();
    if field["kind"] == "file" {
        body.push_str(" (type=file)");
    }
    let bounds = &element["bounds"];
    if role == "canvas"
        && let (Some(w), Some(h)) = (bounds["width"].as_f64(), bounds["height"].as_f64())
        && w > 0.0
        && h > 0.0
    {
        let (w, h) = (w.round() as i64, h.round() as i64);
        body.push_str(&format!(" [size={w}x{h}]"));
    }
    // State comes before the name (Part 4-2 2.7): a long name cut by the line or observe budget never hides that a
    // control is disabled or checked. The prefix is compact and stable: known states in one fixed order, each once.
    let mut states: Vec<&str> = Vec::new();
    let raw = element["states"].as_array().into_iter().flatten();
    let flags = ["required", "filled"].into_iter();
    let flags = flags.filter(|flag| field[*flag] == true);
    for state in raw.filter_map(Value::as_str).chain(flags) {
        if !state.is_empty() && !states.contains(&state) {
            states.push(state);
        }
    }
    // Stable sort: unknown states keep their source order after the known ones.
    states.sort_by_key(|state| state_prefix_rank(state));
    if !states.is_empty() {
        body.push_str(&format!(" [{}]", states.join(", ")));
    }
    if let Some(name) = element["name"].as_str() {
        body.push_str(&format!(" {name:?}"));
    }
    let filled_in = |key: &str| field[key].as_str().filter(|text| !text.is_empty());
    // An empty text field's prompt, when the desktop found one that adds to the name.
    if let Some(placeholder) = filled_in("placeholder") {
        body.push_str(&format!(" placeholder={placeholder:?}"));
    }
    let selected = field["selected"].as_array().into_iter().flatten();
    let labels: Vec<&str> = selected.filter_map(Value::as_str).collect();
    if !labels.is_empty() {
        body.push_str(&format!(" selected={:?}", labels.join(", ")));
    }
    if let Some(exact_value) = filled_in("value") {
        body.push_str(&format!(" value={exact_value:?}"));
    }
    if let Some(text) = element["text"].as_str() {
        body.push_str(&format!(" {text}"));
    }
    if let Some(href) = element["href"].as_str() {
        body.push_str(&format!(" -> {href}"));
    }
    body
}

fn list(values: &Value) -> &[Value] {
    values.as_array().unwrap()
}

/// Every combination of the values a row can show, with characters that need escaping.
fn sample_elements() -> Vec<Value> {
    let names = json!([
        null,
        "",
        "Save",
        "줄\n바꿈 \"quoted\" \\ 'x'",
        "\u{301}e\u{301} \u{200b}\u{1f468}\u{200d}\u{1f469}\t",
    ]);
    let states = json!([
        null,
        [],
        ["checked", "disabled"],
        [
            "busy",
            "offscreen",
            "",
            "busy",
            7,
            "focused",
            "required",
            "modal",
            "checked"
        ],
    ]);
    let fields = json!([
        null,
        {"kind": "file", "required": true, "filled": true},
        {"kind": "text", "filled": true},
        {"kind": "email", "placeholder": "a@b.c \"x\"", "value": ""},
        {"kind": "select", "selected": ["One"], "value": "1"},
        {"selected": ["A \"1\"", "", "\u{301}B'\n", 3, "C"], "required": false},
        {"selected": []},
        {"selected": [1, 2], "value": "줄\r\n"},
        {"selected": ["", ""]},
    ]);
    let mut out = Vec::new();
    for name in list(&names) {
        for state in list(&states) {
            for field in list(&fields) {
                out.push(json!({"role": "textbox", "name": name, "states": state, "field": field}));
                out.push(json!({"name": name, "states": state, "field": field,
                    "text": "본문 \"raw\"", "href": "https://example.com/?q=\"1\""}));
            }
        }
    }
    let bounds = json!([
        {"width": 300.5, "height": 149.4}, {"width": 0, "height": 10}, {"width": -5.0, "height": 10},
        {"width": 5}, null,
    ]);
    for size in list(&bounds) {
        out.push(json!({"role": "canvas", "name": "Chart", "bounds": size, "states": ["pointer"]}));
    }
    out.push(json!({"role": "textbox", "omitted": "sensitive", "name": "Password", "states": ["focused"]}));
    out.push(json!({}));
    for (index, element) in out.iter_mut().enumerate() {
        element["backendNodeId"] = json!(index + 1);
    }
    out
}

#[test]
fn the_shared_buffer_renderer_matches_the_replaced_renderer_byte_for_byte() {
    let mut shared = String::from("kept");
    for element in sample_elements() {
        let start = shared.len();
        render_element_body(&mut shared, &element);
        assert_eq!(&shared[start..], reference_body(&element), "{element}");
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
    let elements = sample_elements();
    let row = |index: usize, element: &Value| format!("[{index}] {}", reference_body(element));
    let numbered: Vec<String> = (1..).zip(&elements).map(|(i, e)| row(i, e)).collect();
    let first = page_text(&page(json!(elements)), None);
    assert_eq!(text_of(&first), numbered.join("\n"));
    let ranges = first.rows.iter().cloned();
    let rows: Vec<&str> = ranges.map(|range| &first.text[range]).collect();
    assert_eq!(rows, numbered);

    // One row changed, the second removed, one added: the diff lines and the whole text of the new snapshot.
    let mut next = elements.clone();
    next[0]["name"] = json!("Renamed \"now\"");
    let removed = next.remove(1);
    let mut added = json!({"role": "button", "name": "New"});
    added["backendNodeId"] = json!(90_000);
    next.push(added.clone());
    let next = page(json!(next));
    let second = page_text(&next, Some(&first.snapshot));
    let mode = &second.shown["mode"];
    assert_eq!(mode, "diff", "{}", second.shown["resetReason"]);
    let renamed = row(1, &next["elements"][0]);
    let new = row(elements.len() + 1, &added);
    let diff = format!("~ {renamed}\n+ {new}\n- {}", row(2, &removed));
    assert_eq!(text_of(&second), diff);
    let mut whole = numbered;
    whole[0] = renamed;
    whole.remove(1);
    whole.push(new);
    assert_eq!(second.text.as_str(), whole.join("\n"));

    let third = page_text(&next, Some(&second.snapshot));
    assert_starts(&third, "no change since ");
}

#[test]
fn a_field_that_gets_filled_or_cleared_shows_in_the_row_and_the_diff() {
    let field = |kind: &str, filled: bool| json!([{"backendNodeId": 1, "role": "textbox", "name": "Email", "field": {"kind": kind, "filled": filled}}]);
    let empty = page_text(&page(field("email", false)), None);
    assert_eq!(text_of(&empty), "[1] textbox \"Email\"");
    let filled = page_text(&page(field("email", true)), Some(&empty.snapshot));
    assert_eq!(text_of(&filled), "~ [1] textbox [filled] \"Email\"");
    let cleared = page_text(&page(field("email", false)), Some(&filled.snapshot));
    assert_eq!(text_of(&cleared), "~ [1] textbox \"Email\"");
}

#[test]
fn filled_is_left_out_where_the_row_already_says_it() {
    let cases = json!([
        [{"role": "checkbox", "name": "Terms", "states": ["checked"], "field": {"kind": "checkbox", "filled": true}},
            "checkbox [checked] \"Terms\""],
        [{"role": "radio", "name": "Red", "field": {"kind": "radio", "filled": true}}, "radio \"Red\""],
        [{"role": "combobox", "name": "Size", "field": {"kind": "select", "filled": true, "selected": ["Large"]}},
            "combobox \"Size\" selected=\"Large\""],
        [{"role": "slider", "name": "Volume", "field": {"kind": "range", "filled": true, "value": "4"}},
            "slider \"Volume\" value=\"4\""],
        [{"role": "button", "name": "Upload", "field": {"kind": "file", "filled": true}},
            "button (type=file) [filled] \"Upload\""],
        [{"role": "textbox", "omitted": "sensitive", "field": {"kind": "password", "filled": true}},
            "textbox (omitted: sensitive)"],
    ]);
    for case in list(&cases) {
        let mut out = String::new();
        render_element_body(&mut out, &case[0]);
        assert_eq!(out, case[1], "{}", case[0]);
    }
}

/// A change the row's text cannot show still names the row, so "no change" is only said when nothing changed.
#[test]
fn a_change_the_row_text_cannot_show_still_names_the_row() {
    let heading = |level: u64| {
        page(json!([{"backendNodeId": 1, "role": "heading", "name": "Plan", "level": level}]))
    };
    let first = page_text(&heading(2), None);
    let second = page_text(&heading(3), Some(&first.snapshot));
    assert_eq!(text_of(&second), "~ [1] heading \"Plan\"");
}

#[test]
fn rows_that_only_moved_are_reported_as_an_order_change() {
    let row =
        |id: u64| json!({"backendNodeId": id, "role": "listitem", "name": format!("Task {id}")});
    let tasks = |ids: [u64; 3]| page(json!(ids.map(row)));
    let first = page_text(&tasks([1, 2, 3]), None);
    let moved = page_text(&tasks([3, 1, 2]), Some(&first.snapshot));
    assert_eq!(text_of(&moved), "(order changed)");
    let same = page_text(&tasks([3, 1, 2]), Some(&moved.snapshot));
    assert_starts(&same, "no change since ");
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
    assert_eq!(rows.len(), built.rows.len());
    assert_eq!(rows[0], "[1] button \"Save  all\"");
    assert_eq!(rows[1], "[4] text Save all files");

    // A new element is numbered after every element of the base, left out or not.
    let mut next = elements;
    let new = json!({"frameId": "f", "backendNodeId": 12, "role": "button", "name": "New"});
    next.as_array_mut().unwrap().push(new);
    let second = page_text(&page(next), Some(&built.snapshot));
    assert_eq!(text_of(&second), "+ [12] button \"New\"");
}

#[test]
fn a_scrolled_page_says_where_it_is_in_one_line() {
    let at = |scroll: Value| {
        let mut page = page(json!([{"backendNodeId": 1, "role": "button", "name": "Save"}]));
        page["scroll"] = scroll;
        page
    };
    let first = page_text(&at(json!({"x": 0, "y": 1200.4, "maxY": 5400})), None);
    assert_eq!(text_of(&first), "scroll: y=1200/5400\n[1] button \"Save\"");
    let still = at(json!({"x": 0, "y": 1200, "maxY": 5400}));
    let still = page_text(&still, Some(&first.snapshot));
    assert_starts(&still, "no change since ");
    let moved = at(json!({"x": 40, "y": 2000, "maxX": 80, "maxY": 5400}));
    let moved = page_text(&moved, Some(&still.snapshot));
    assert_starts(&moved, "scroll: y=2000/5400 x=40/80\nno change since ");
    let cases = json!([
        [{"x": 0, "y": 700}, "scroll: y=700"],
        [{"x": 0, "y": 0, "maxY": 900}, "scroll: y=0/900"],
        // A page that does not scroll, or a backend that only says its boxes count from the viewport.
        [{"x": 0, "y": 0, "maxX": 0, "maxY": 0}, null],
        [{"x": 0, "y": 0}, null],
        [{"x": null, "y": "9"}, null],
        [null, null],
    ]);
    for case in list(&cases) {
        let built = page_text(&at(case[0].clone()), None);
        let line = text_of(&built).lines().next().unwrap();
        let scroll = line.starts_with("scroll:").then_some(line);
        assert_eq!(scroll, case[1].as_str(), "{case}");
    }
}
