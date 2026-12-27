//! The shared-buffer row renderer against the renderer it replaced, byte for byte.

use super::super::StoredTabObservation;
use super::{ObserveMeta, build_observation, render_element_body};
use serde_json::{Value, json};

/// Order of the compact state prefix: value states, then states that block or limit actuation, then visibility.
fn state_prefix_rank(state: &str) -> usize {
    const ORDER: [&str; 13] = [
        "checked",
        "mixed",
        "selected",
        "pressed",
        "expanded",
        "collapsed",
        "filled",
        "disabled",
        "readonly",
        "required",
        "focused",
        "occluded",
        "offscreen",
    ];
    ORDER
        .iter()
        .position(|known| *known == state)
        .unwrap_or(ORDER.len())
}

fn reference_body(element: &Value) -> String {
    let role = element["role"].as_str().unwrap_or("generic");
    if let Some(reason) = element["omitted"].as_str() {
        return format!("{role} (omitted: {reason})");
    }
    let mut body = role.to_owned();
    if element
        .get("field")
        .and_then(|field| field.get("kind"))
        .and_then(Value::as_str)
        == Some("file")
    {
        body.push_str(" (type=file)");
    }
    if role == "canvas"
        && let Some(bounds) = element.get("bounds").and_then(Value::as_object)
        && let (Some(w), Some(h)) = (
            bounds.get("width").and_then(Value::as_f64),
            bounds.get("height").and_then(Value::as_f64),
        )
        && w > 0.0
        && h > 0.0
    {
        body.push_str(&format!(
            " [size={}x{}]",
            w.round() as i64,
            h.round() as i64
        ));
    }
    // State comes before the name (Part 4-2 2.7): a long name cut by the line or observe budget never hides that a
    // control is disabled or checked. The prefix is compact and stable: known states in one fixed order, each once.
    let mut states: Vec<&str> = Vec::new();
    let required = element
        .get("field")
        .and_then(|field| field.get("required"))
        .and_then(Value::as_bool)
        == Some(true);
    let filled = element["field"]["filled"] == true;
    let raw = element["states"].as_array().into_iter().flatten();
    for state in raw
        .filter_map(Value::as_str)
        .chain(required.then_some("required"))
        .chain(filled.then_some("filled"))
    {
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
    // An empty text field's prompt, when the desktop found one that adds to the name.
    if let Some(placeholder) = element
        .get("field")
        .and_then(|field| field.get("placeholder"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        body.push_str(&format!(" placeholder={placeholder:?}"));
    }
    if let Some(selected) = element
        .get("field")
        .and_then(|field| field.get("selected"))
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
    {
        let labels: Vec<&str> = selected.iter().filter_map(Value::as_str).collect();
        if !labels.is_empty() {
            body.push_str(&format!(" selected={:?}", labels.join(", ")));
        }
    }
    if let Some(exact_value) = element
        .get("field")
        .and_then(|field| field.get("value"))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        body.push_str(&format!(" value={exact_value:?}"));
    }
    if let Some(text) = element["text"].as_str() {
        body.push(' ');
        body.push_str(text);
    }
    if let Some(href) = element["href"].as_str() {
        body.push_str(&format!(" -> {href}"));
    }
    body
}

/// Every combination of the values a row can show, with characters that need escaping.
fn sample_elements() -> Vec<Value> {
    let names = [
        json!(null),
        json!(""),
        json!("Save"),
        json!("줄\n바꿈 \"quoted\" \\ 'x'"),
        json!("\u{301}e\u{301} \u{200b}\u{1f468}\u{200d}\u{1f469}\t"),
    ];
    let states = [
        json!(null),
        json!([]),
        json!(["checked", "disabled"]),
        json!([
            "busy",
            "offscreen",
            "",
            "busy",
            7,
            "focused",
            "required",
            "modal",
            "checked"
        ]),
    ];
    let fields = [
        json!(null),
        json!({"kind": "file", "required": true, "filled": true}),
        json!({"kind": "text", "filled": true}),
        json!({"kind": "email", "placeholder": "a@b.c \"x\"", "value": ""}),
        json!({"kind": "select", "selected": ["One"], "value": "1"}),
        json!({"selected": ["A \"1\"", "", "\u{301}B'\n", 3, "C"], "required": false}),
        json!({"selected": []}),
        json!({"selected": [1, 2], "value": "줄\r\n"}),
        json!({"selected": ["", ""]}),
    ];
    let mut out = Vec::new();
    for name in &names {
        for state in &states {
            for field in &fields {
                out.push(json!({"role": "textbox", "name": name, "states": state, "field": field}));
                out.push(json!({"name": name, "states": state, "field": field,
                    "text": "본문 \"raw\"", "href": "https://example.com/?q=\"1\""}));
            }
        }
    }
    for bounds in [
        json!({"width": 300.5, "height": 149.4}),
        json!({"width": 0, "height": 10}),
        json!({"width": -5.0, "height": 10}),
        json!({"width": 5}),
        json!(null),
    ] {
        out.push(
            json!({"role": "canvas", "name": "Chart", "bounds": bounds, "states": ["pointer"]}),
        );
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

fn observe(elements: &[Value], previous: Option<&StoredTabObservation>) -> super::BuiltObservation {
    let meta = ObserveMeta {
        interactive_only: false,
        full_page: false,
        scope: None,
        want_diff: previous.is_some(),
        base_observation_id: None,
        delta_capable: false,
    };
    let page = json!({"url": "https://example.com", "surfaceGeneration": 1, "elements": elements});
    build_observation(&page, &json!({"id": "tab-1"}), 1, false, &meta, previous)
}

#[test]
fn full_and_diff_snapshots_keep_their_text_with_one_shared_buffer() {
    let elements = sample_elements();
    let numbered: Vec<String> = elements
        .iter()
        .enumerate()
        .map(|(i, element)| format!("[{}] {}", i + 1, reference_body(element)))
        .collect();
    let first = observe(&elements, None);
    assert_eq!(first.shown["indexedText"], json!(numbered.join("\n")));
    let rows: Vec<&str> = first
        .rows
        .iter()
        .map(|row| &first.text[row.clone()])
        .collect();
    assert_eq!(rows, numbered);

    // One row changed, the second removed, one added: the diff lines and the whole text of the new snapshot.
    let mut next = elements.clone();
    next[0]["name"] = json!("Renamed \"now\"");
    let removed = next.remove(1);
    let mut added = json!({"role": "button", "name": "New"});
    added["backendNodeId"] = json!(90_000);
    next.push(added.clone());
    let second = observe(&next, Some(&first.snapshot));
    assert_eq!(
        second.shown["mode"],
        json!("diff"),
        "{}",
        second.shown["resetReason"]
    );
    let new_index = elements.len() + 1;
    assert_eq!(
        second.shown["indexedText"],
        json!(format!(
            "~ [1] {}\n+ [{new_index}] {}\n- [2] {}",
            reference_body(&next[0]),
            reference_body(&added),
            reference_body(&removed)
        ))
    );
    let mut whole = numbered;
    whole[0] = format!("[1] {}", reference_body(&next[0]));
    whole.remove(1);
    whole.push(format!("[{new_index}] {}", reference_body(&added)));
    assert_eq!(second.text.as_str(), whole.join("\n"));

    let third = observe(&next, Some(&second.snapshot));
    assert!(
        third.shown["indexedText"]
            .as_str()
            .is_some_and(|text| text.starts_with("no change since ")),
        "{}",
        third.shown["indexedText"]
    );
}

fn page_text(page: &Value, previous: Option<&StoredTabObservation>) -> super::BuiltObservation {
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

fn text_of(built: &super::BuiltObservation) -> &str {
    built.shown["indexedText"].as_str().unwrap()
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
    for (element, row) in [
        (
            json!({"role": "checkbox", "name": "Terms", "states": ["checked"], "field": {"kind": "checkbox", "filled": true}}),
            "checkbox [checked] \"Terms\"",
        ),
        (
            json!({"role": "radio", "name": "Red", "field": {"kind": "radio", "filled": true}}),
            "radio \"Red\"",
        ),
        (
            json!({"role": "combobox", "name": "Size", "field": {"kind": "select", "filled": true, "selected": ["Large"]}}),
            "combobox \"Size\" selected=\"Large\"",
        ),
        (
            json!({"role": "slider", "name": "Volume", "field": {"kind": "range", "filled": true, "value": "4"}}),
            "slider \"Volume\" value=\"4\"",
        ),
        (
            json!({"role": "button", "name": "Upload", "field": {"kind": "file", "filled": true}}),
            "button (type=file) [filled] \"Upload\"",
        ),
        (
            json!({"role": "textbox", "omitted": "sensitive", "field": {"kind": "password", "filled": true}}),
            "textbox (omitted: sensitive)",
        ),
    ] {
        let mut out = String::new();
        render_element_body(&mut out, &element);
        assert_eq!(out, row);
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
    let first = page_text(&page(json!([row(1), row(2), row(3)])), None);
    let moved = page_text(
        &page(json!([row(3), row(1), row(2)])),
        Some(&first.snapshot),
    );
    assert_eq!(text_of(&moved), "(order changed)");
    let same = page_text(
        &page(json!([row(3), row(1), row(2)])),
        Some(&moved.snapshot),
    );
    assert!(
        text_of(&same).starts_with("no change since "),
        "{}",
        text_of(&same)
    );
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
    let numbers = |built: &super::BuiltObservation| -> Vec<u64> {
        built.shown["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["index"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(numbers(&built), [1, 4, 5, 6, 7, 8, 9, 10, 11]);
    let rows: Vec<&str> = text_of(&built).lines().collect();
    assert_eq!(rows.len(), built.rows.len());
    assert_eq!(rows[0], "[1] button \"Save  all\"");
    assert_eq!(rows[1], "[4] text Save all files");

    // A new element is numbered after every element of the base, left out or not.
    let mut next = elements;
    next.as_array_mut()
        .unwrap()
        .push(json!({"frameId": "f", "backendNodeId": 12, "role": "button", "name": "New"}));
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
    let still = page_text(
        &at(json!({"x": 0, "y": 1200, "maxY": 5400})),
        Some(&first.snapshot),
    );
    assert!(
        text_of(&still).starts_with("no change since "),
        "{}",
        text_of(&still)
    );
    let moved = page_text(
        &at(json!({"x": 40, "y": 2000, "maxX": 80, "maxY": 5400})),
        Some(&still.snapshot),
    );
    let text = text_of(&moved);
    assert!(
        text.starts_with("scroll: y=2000/5400 x=40/80\nno change since "),
        "{text}"
    );
    for (scroll, line) in [
        (json!({"x": 0, "y": 700}), Some("scroll: y=700")),
        (
            json!({"x": 0, "y": 0, "maxY": 900}),
            Some("scroll: y=0/900"),
        ),
        // A page that does not scroll, or a backend that only says its boxes count from the viewport.
        (json!({"x": 0, "y": 0, "maxX": 0, "maxY": 0}), None),
        (json!({"x": 0, "y": 0}), None),
        (json!({"x": null, "y": "9"}), None),
        (json!(null), None),
    ] {
        let built = page_text(&at(scroll), None);
        let first_line = text_of(&built).lines().next().unwrap().to_owned();
        assert_eq!(
            first_line
                .starts_with("scroll:")
                .then_some(first_line.as_str()),
            line
        );
    }
}
