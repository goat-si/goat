//! The shared-buffer row renderer against the renderer it replaced, byte for byte.

use super::super::StoredTabObservation;
use super::{ObserveMeta, build_observation, render_element_body};
use serde_json::{Value, json};

/// Order of the compact state prefix: value states, then states that block or limit actuation, then visibility.
fn state_prefix_rank(state: &str) -> usize {
    const ORDER: [&str; 12] = [
        "checked",
        "mixed",
        "selected",
        "pressed",
        "expanded",
        "collapsed",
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
    let raw = element["states"].as_array().into_iter().flatten();
    for state in raw
        .filter_map(Value::as_str)
        .chain(required.then_some("required"))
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
        json!({"kind": "file", "required": true}),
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
