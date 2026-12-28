use serde_json::json;

use super::*;

fn named(role: Option<&str>, label: Option<&str>) -> ExpectedElement {
    ExpectedElement {
        role: role.map(str::to_owned),
        label_contains: label.map(str::to_owned),
        ..ExpectedElement::default()
    }
}

/// A whole read of a window with these rows.
fn read(elements: Value, observations: Value) -> Value {
    json!({"elements": elements, "observations": observations, "elements_complete": true})
}

#[test]
fn roles_and_labels_match_as_the_driver_matched_them() {
    let state = read(
        json!([{"element_index": 1, "role": "AXButton", "label": "Save As…"}]),
        json!([]),
    );
    for (role, label) in [
        (Some("push button"), None),
        (Some("AXButton"), Some("save")),
        (None, Some("AS")),
    ] {
        assert_eq!(
            element_in(Some(&state), &named(role, label)),
            Check::Satisfied,
            "{role:?} {label:?}"
        );
    }
    assert_eq!(
        element_in(Some(&state), &named(Some("checkbox"), Some("save"))),
        Check::Unsatisfied
    );
    // What names nothing must not pass for an element that is gone.
    for (role, label) in [
        (None, None),
        (Some(" "), None),
        (Some("버튼"), Some("save")),
        (Some("button"), Some(" ")),
    ] {
        assert_eq!(
            element_in(Some(&state), &named(role, label)),
            Check::Unknown,
            "{role:?} {label:?}"
        );
    }
}

#[test]
fn an_element_is_absent_only_from_a_whole_trusted_read() {
    let missing = named(None, Some("Missing"));
    let whole = read(json!([{"role": "AXButton", "label": "Go"}]), json!([]));
    assert_eq!(element_in(Some(&whole), &missing), Check::Unsatisfied);
    for (field, value) in [
        ("elements_complete", json!(false)),
        ("elements_complete", Value::Null),
        ("truncated", json!(true)),
        ("observations", Value::Null),
        ("observations_truncated", json!(true)),
        ("degraded", json!(true)),
        ("elements", Value::Null),
    ] {
        let mut state = whole.clone();
        state[field] = value.clone();
        assert_eq!(
            element_in(Some(&state), &missing),
            Check::Unknown,
            "{field}: {value}"
        );
    }
    assert_eq!(element_in(None, &missing), Check::Unknown);
}

#[test]
fn web_content_proves_nothing() {
    let page = read(
        json!([
            {"element_index": 0, "role": "AXWebArea", "label": "Page"},
            {"element_index": 1, "parent_index": 0, "role": "AXButton", "label": "Pay"},
            {"element_index": 2, "role": "AXButton", "label": "Reload"}
        ]),
        json!([]),
    );
    assert_eq!(
        element_in(Some(&page), &named(None, Some("Pay"))),
        Check::Unknown
    );
    assert_eq!(
        element_in(Some(&page), &named(None, Some("Missing"))),
        Check::Unknown
    );
    // A control of the browser itself is still trusted.
    assert_eq!(
        element_in(Some(&page), &named(None, Some("Reload"))),
        Check::Satisfied
    );
    let flagged = read(
        json!([{"role": "AXButton", "label": "Pay", "in_web_content": true}]),
        json!([]),
    );
    assert_eq!(
        element_in(Some(&flagged), &named(None, Some("Pay"))),
        Check::Unknown
    );
}

#[test]
fn state_needs_one_match_that_reports_it() {
    let state = read(
        json!([
            {"role": "AXTextField", "label": "Title", "value": "old", "enabled": true},
            {"role": "AXCheckBox", "label": "One", "selected": false},
            {"role": "AXCheckBox", "label": "Two", "selected": true}
        ]),
        // The caption beside the field, and a display that is only a row to read.
        json!([
            {"role": "AXStaticText", "label": "Title", "value": "caption"},
            {"role": "AXStaticText", "label": "Count", "value": "12"}
        ]),
    );
    let title = |value: &str| ExpectedElement {
        value: Some(value.to_owned()),
        ..named(None, Some("Title"))
    };
    assert_eq!(element_in(Some(&state), &title("old")), Check::Satisfied);
    assert_eq!(
        element_in(Some(&state), &title("caption")),
        Check::Unsatisfied
    );
    let count = ExpectedElement {
        value: Some("12".to_owned()),
        ..named(Some("AXStaticText"), Some("count"))
    };
    assert_eq!(element_in(Some(&state), &count), Check::Satisfied);
    let selected = |label: Option<&str>| ExpectedElement {
        selected: Some(true),
        ..named(Some("AXCheckBox"), label)
    };
    assert_eq!(
        element_in(Some(&state), &selected(Some("Two"))),
        Check::Satisfied
    );
    assert_eq!(
        element_in(Some(&state), &selected(Some("One"))),
        Check::Unsatisfied
    );
    assert_eq!(
        element_in(Some(&state), &selected(None)),
        Check::Unknown,
        "two of them match"
    );
    // The field does not say whether it is selected.
    let title_selected = ExpectedElement {
        selected: Some(true),
        ..named(None, Some("Title"))
    };
    assert_eq!(element_in(Some(&state), &title_selected), Check::Unknown);
}

#[test]
fn a_window_counts_only_with_its_owner() {
    let list = |windows: Value| json!({ "windows": windows });
    let mine = list(json!([{"window_id": 7, "pid": 42}]));
    let others = list(json!([{"window_id": 7, "pid": 43}, {"window_id": 8, "pid": 42}]));
    let nobodys = list(json!([{"window_id": 7, "pid": null}]));
    for (reply, exists, expected) in [
        (&mine, true, Check::Satisfied),
        (&mine, false, Check::Unsatisfied),
        (&others, true, Check::Unsatisfied),
        (&others, false, Check::Satisfied),
        (&nobodys, true, Check::Unknown),
        (&nobodys, false, Check::Unknown),
    ] {
        assert_eq!(
            window_listed(Some(reply), 42, 7, exists),
            expected,
            "{reply} {exists}"
        );
    }
    assert_eq!(window_listed(None, 42, 7, false), Check::Unknown);
}
